// @vitest-environment jsdom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  EMPTY_TOAST_SNAPSHOT,
  ToastHost,
  createToastStore,
  detectActiveModalDialog,
  type ToastStore,
} from "./Toast";
import {
  canTransitionDisplay,
  resetToastMotionCacheForTests,
  runToastExitTransition,
  supportsNativePopover,
  supportsTopLayerExit,
} from "./toastMotion";

function installMatchMediaMock(initialMatches: Record<string, boolean> = {}) {
  const state = new Map<string, boolean>(Object.entries(initialMatches));
  const listeners = new Map<string, Set<() => void>>();

  const matchMedia = vi.fn((query: string): MediaQueryList => {
    const queryListeners = listeners.get(query) ?? new Set<() => void>();
    listeners.set(query, queryListeners);
    return {
      get matches() {
        return state.get(query) ?? false;
      },
      media: query,
      onchange: null,
      addEventListener: (_event: string, listener: EventListenerOrEventListenerObject) => {
        if (typeof listener === "function") {
          queryListeners.add(listener as () => void);
        }
      },
      removeEventListener: (_event: string, listener: EventListenerOrEventListenerObject) => {
        if (typeof listener === "function") {
          queryListeners.delete(listener as () => void);
        }
      },
      addListener: () => undefined,
      removeListener: () => undefined,
      dispatchEvent: () => true,
    } as unknown as MediaQueryList;
  });

  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: matchMedia,
  });

  return {
    matchMedia,
    setMatches(query: string, matches: boolean) {
      state.set(query, matches);
      for (const listener of listeners.get(query) ?? []) {
        listener();
      }
    },
  };
}

function installNativePopoverMock() {
  const originalPopoverDescriptor = Object.getOwnPropertyDescriptor(
    HTMLElement.prototype,
    "popover",
  );
  const showPopover = vi.fn(function (this: HTMLElement) {
    this.setAttribute("data-mock-popover-open", "true");
  });
  const hidePopover = vi.fn(function (this: HTMLElement) {
    this.removeAttribute("data-mock-popover-open");
  });
  const originalMatches = HTMLElement.prototype.matches;

  Object.defineProperty(HTMLElement.prototype, "popover", {
    configurable: true,
    get() {
      return this.getAttribute("popover");
    },
    set(val: string | null) {
      if (val === null) this.removeAttribute("popover");
      else this.setAttribute("popover", val);
    },
  });
  (HTMLElement.prototype as unknown as Record<string, unknown>).showPopover =
    showPopover;
  (HTMLElement.prototype as unknown as Record<string, unknown>).hidePopover =
    hidePopover;
  HTMLElement.prototype.matches = function (selector: string) {
    if (selector === ":popover-open") {
      return this.hasAttribute("data-mock-popover-open");
    }
    return originalMatches.call(this, selector);
  };

  return {
    showPopover,
    hidePopover,
    restore() {
      if (originalPopoverDescriptor) {
        Object.defineProperty(
          HTMLElement.prototype,
          "popover",
          originalPopoverDescriptor,
        );
      } else {
        Reflect.deleteProperty(HTMLElement.prototype, "popover");
      }
      Reflect.deleteProperty(HTMLElement.prototype, "showPopover");
      Reflect.deleteProperty(HTMLElement.prototype, "hidePopover");
      HTMLElement.prototype.matches = originalMatches;
    },
  };
}

describe("toastStore", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-12-13T12:00:00.000Z"));
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("applies default durations per variant and persists actions, technical warnings, and errors", () => {
    const store = createToastStore();

    store.success("Saved");
    store.info("Queued");
    store.warning("Slow mesh");
    const warningWithTech = store.warning("Check parameters", "Unusual value", {
      technical: "alpha=1.2",
    });
    const successWithAction = store.success("Completed", undefined, {
      action: { label: "View", onClick: () => undefined },
    });
    const errorId = store.error("Solver failed", "Diverged");
    const explicitTimedError = store.error("Transient error", undefined, {
      durationMs: 2_500,
    });

    expect(store.getSnapshot().items.map((item) => item.durationMs)).toEqual([
      4_000,
      5_500,
      8_000,
      null,
      null,
      null,
      2_500,
    ]);

    vi.advanceTimersByTime(2_499);
    expect(store.getSnapshot().items.some((i) => i.id === explicitTimedError)).toBe(true);
    vi.advanceTimersByTime(1);
    expect(store.getSnapshot().items.some((i) => i.id === explicitTimedError)).toBe(false);

    vi.advanceTimersByTime(1_499); // t = 3999
    expect(store.getSnapshot().items.some((i) => i.title === "Saved")).toBe(true);
    vi.advanceTimersByTime(1); // t = 4000
    expect(store.getSnapshot().items.some((i) => i.title === "Saved")).toBe(false);

    vi.advanceTimersByTime(1_500); // t = 5500
    expect(store.getSnapshot().items.some((i) => i.title === "Queued")).toBe(false);

    vi.advanceTimersByTime(2_500); // t = 8000
    expect(store.getSnapshot().items.some((i) => i.title === "Slow mesh")).toBe(false);

    vi.advanceTimersByTime(60_000);
    expect(store.getSnapshot().items.map((item) => item.id)).toEqual([
      warningWithTech,
      successWithAction,
      errorId,
    ]);

    store.dispose();
  });

  it("deduplicates by explicit id in place and by dedupeKey moving to newest slot", () => {
    const store = createToastStore();

    const firstId = store.notify({
      id: "cmd-1",
      source: "command",
      variant: "info",
      title: "Build mesh",
      description: "Pending",
      commandId: "mesh.build",
      commandStatus: "pending",
    });
    const secondId = store.success("Copied value", undefined, {
      source: "inspector",
    });

    // Update cmd-1 with identical content -> stays in place, repeatCount increments.
    store.notify({
      id: "cmd-1",
      source: "command",
      variant: "info",
      title: "Build mesh",
      description: "Pending",
      commandId: "mesh.build",
      commandStatus: "pending",
    });
    expect(store.getSnapshot().items[0]?.id).toBe(firstId);
    expect(store.getSnapshot().items[0]?.repeatCount).toBe(2);

    // Transition cmd-1 status -> updates in place and resets repeatCount to 1.
    store.notify({
      id: "cmd-1",
      source: "command",
      variant: "error",
      title: "Build mesh",
      description: "Failed to mesh",
      commandId: "mesh.build",
      commandStatus: "failed",
    });
    expect(store.getSnapshot().items[0]?.id).toBe(firstId);
    expect(store.getSnapshot().items[0]?.variant).toBe("error");
    expect(store.getSnapshot().items[0]?.commandStatus).toBe("failed");
    expect(store.getSnapshot().items[0]?.repeatCount).toBe(1);

    // Advance 3s on secondId, then push duplicate by dedupeKey -> moves to newest, resets timer, bumps repeatCount.
    store.info("Third notice");
    vi.advanceTimersByTime(3_000);
    const dedupedId = store.success("Copied value", undefined, {
      source: "inspector",
    });
    expect(dedupedId).toBe(secondId);

    const items = store.getSnapshot().items;
    expect(items[items.length - 1]?.id).toBe(secondId);
    expect(items[items.length - 1]?.repeatCount).toBe(2);

    // Timer was reset to full 4000ms (still alive at +3999ms).
    vi.advanceTimersByTime(3_999);
    expect(store.getSnapshot().items.some((i) => i.id === secondId)).toBe(true);
    vi.advanceTimersByTime(1);
    expect(store.getSnapshot().items.some((i) => i.id === secondId)).toBe(false);

    store.dispose();
  });

  it("bounds buffer to 20 records and evicts oldest non-error before error toasts", () => {
    const store = createToastStore();

    const firstError = store.error("Critical error 0");
    const firstInfo = store.info("Info 1", undefined, { durationMs: null });
    for (let index = 2; index < 20; index += 1) {
      store.info(`Info ${index}`, undefined, { durationMs: null });
    }
    expect(store.getSnapshot().items).toHaveLength(20);

    // 21st toast should evict `firstInfo`, NOT `firstError`.
    store.info("Info 20", undefined, { durationMs: null });
    const ids = store.getSnapshot().items.map((item) => item.id);
    expect(ids).toHaveLength(20);
    expect(ids).toContain(firstError);
    expect(ids).not.toContain(firstInfo);

    // If all 20 are errors, oldest error is evicted to stay strictly bounded.
    store.dismissAll();
    const err0 = store.error("Err 0");
    for (let index = 1; index <= 20; index += 1) {
      store.error(`Err ${index}`);
    }
    expect(store.getSnapshot().items).toHaveLength(20);
    expect(store.getSnapshot().items.some((item) => item.id === err0)).toBe(false);

    store.dispose();
  });

  it("tracks exact remaining time across overlapping pause reasons and details expansion", () => {
    const store = createToastStore();
    const id = store.success("Applied", undefined, { technical: "ok" });

    vi.advanceTimersByTime(1_500);
    store.pauseTimer(id, "hover");
    store.pauseTimer(id, "focus");

    vi.advanceTimersByTime(10_000);
    expect(store.getSnapshot().items).toHaveLength(1);

    // Releasing hover while focus is still held must keep timer paused.
    store.resumeTimer(id, "hover");
    vi.advanceTimersByTime(10_000);
    expect(store.getSnapshot().items).toHaveLength(1);

    // Expanding details also holds the timer paused.
    store.setExpanded(id, true);
    expect(store.getSnapshot().items[0]?.expanded).toBe(true);
    store.resumeTimer(id, "focus");
    vi.advanceTimersByTime(10_000);
    expect(store.getSnapshot().items).toHaveLength(1);

    // Collapsing details resumes with exact remaining 2500ms.
    store.setExpanded(id, false);
    expect(store.getSnapshot().items[0]?.expanded).toBe(false);
    vi.advanceTimersByTime(2_499);
    expect(store.getSnapshot().items).toHaveLength(1);
    vi.advanceTimersByTime(1);
    expect(store.getSnapshot().items).toHaveLength(0);

    store.dispose();
  });

  it("pauses timers during modal suppression and emits one coalesced announcement on flush", () => {
    const store = createToastStore();
    const initialId = store.success("Initial");
    const beforeModalSeq = store.getSnapshot().announcement?.seq ?? 0;

    vi.advanceTimersByTime(1_000);
    store.setModalSuppressed(true);

    // Incoming toasts queue silently without advancing announcement seq.
    store.info("Background update", "Step 1");
    store.error("Background failure", "Network lost");
    expect(store.getSnapshot().announcement?.seq).toBe(beforeModalSeq);

    // Timers stay frozen while modal is open.
    vi.advanceTimersByTime(10_000);
    expect(store.getSnapshot().items.some((item) => item.id === initialId)).toBe(true);

    // Closing modal resumes timers and emits one coalesced assertive announcement.
    store.setModalSuppressed(false);
    const flushed = store.getSnapshot().announcement;
    expect(flushed).not.toBeNull();
    expect(flushed?.priority).toBe("assertive");
    expect(flushed?.text).toBe(
      "Background failure. Network lost (2 new notifications)",
    );

    // Initial toast finishes its remaining 3000ms.
    vi.advanceTimersByTime(2_999);
    expect(store.getSnapshot().items.some((item) => item.id === initialId)).toBe(true);
    vi.advanceTimersByTime(1);
    expect(store.getSnapshot().items.some((item) => item.id === initialId)).toBe(false);

    store.dispose();
  });

  it("supports dismissBySource without touching other sources", () => {
    const store = createToastStore();
    store.notify({ source: "command", title: "Cmd 1" });
    store.notify({ source: "inspector", title: "Inspector 1" });
    store.notify({ source: "command", title: "Cmd 2" });

    store.dismissBySource("command");
    expect(store.getSnapshot().items.map((item) => item.title)).toEqual([
      "Inspector 1",
    ]);

    store.dispose();
  });

  it("quietly updates action via updateAction without bumping repeatCount or re-announcing, and promotes timed toasts to persistent", () => {
    const store = createToastStore();
    const firstClick = vi.fn();
    const secondClick = vi.fn();

    const id = store.notify({
      id: "cmd-7",
      source: "command",
      variant: "warning",
      title: "Run stage",
      description: "Stage failed",
      commandId: "study.run",
      commandStatus: "failed",
    });
    // Repeat once so repeatCount === 2.
    store.notify({
      id: "cmd-7",
      source: "command",
      variant: "warning",
      title: "Run stage",
      description: "Stage failed",
      commandId: "study.run",
      commandStatus: "failed",
    });

    const seqBefore = store.getSnapshot().announcement?.seq;
    expect(store.getSnapshot().items[0]?.repeatCount).toBe(2);
    expect(store.getSnapshot().items[0]?.durationMs).toBe(8_000);

    // Upgrade action quietly -> becomes persistent without repeatCount or announcement bump.
    store.updateAction(id, { label: "Review failure", onClick: firstClick });
    expect(store.getSnapshot().items[0]?.repeatCount).toBe(2);
    expect(store.getSnapshot().items[0]?.durationMs).toBeNull();
    expect(store.getSnapshot().items[0]?.action?.label).toBe("Review failure");
    expect(store.getSnapshot().announcement?.seq).toBe(seqBefore);

    // Must not auto-dismiss after upgrading to persistent action.
    vi.advanceTimersByTime(60_000);
    expect(store.getSnapshot().items).toHaveLength(1);

    // Replace action again cleanly.
    store.updateAction(id, { label: "Diagnostics", onClick: secondClick });
    expect(store.getSnapshot().items[0]?.action?.label).toBe("Diagnostics");
    expect(store.getSnapshot().items[0]?.repeatCount).toBe(2);
    expect(store.getSnapshot().announcement?.seq).toBe(seqBefore);

    store.dispose();
  });

  it("clears announcement when last toast is dismissed and ignores stale completeDismiss on revived toast", () => {
    const store = createToastStore();
    const id = store.info("Transient", undefined, { id: "revive-1" });
    expect(store.getSnapshot().announcement).not.toBeNull();

    // Reviving while closing must prevent stale completeDismiss from deleting the entry.
    store.beginDismiss(id);
    expect(store.getSnapshot().items[0]?.closing).toBe(true);
    store.notify({
      id: "revive-1",
      variant: "info",
      title: "Transient",
    });
    expect(store.getSnapshot().items[0]?.closing).toBe(false);
    store.completeDismiss(id);
    expect(store.getSnapshot().items).toHaveLength(1);

    // Dismissing last toast resets announcement to null.
    store.dismiss(id);
    expect(store.getSnapshot().items).toHaveLength(0);
    expect(store.getSnapshot().announcement).toBeNull();

    store.dispose();
  });
});

describe("toastMotion", () => {
  const originalCSS = window.CSS;
  const originalGetComputedStyle = window.getComputedStyle;

  beforeEach(() => {
    resetToastMotionCacheForTests();
    installMatchMediaMock();
  });

  afterEach(() => {
    resetToastMotionCacheForTests();
    Object.defineProperty(window, "CSS", {
      configurable: true,
      writable: true,
      value: originalCSS,
    });
    window.getComputedStyle = originalGetComputedStyle;
    vi.useRealTimers();
  });

  it("probes discrete display transitions beyond CSS.supports (Firefox bug 1882408)", () => {
    Object.defineProperty(window, "CSS", {
      configurable: true,
      writable: true,
      value: {
        supports: (prop: string, val: string) =>
          (prop === "transition-behavior" && val === "allow-discrete") ||
          (prop === "overlay" && val === "auto"),
      },
    });

    // Firefox 129+ snaps display straight to none even though CSS.supports is true.
    window.getComputedStyle = ((el: Element) => ({
      display: (el as HTMLElement).style.display || "block",
    })) as typeof window.getComputedStyle;

    expect(canTransitionDisplay()).toBe(false);
    expect(supportsTopLayerExit()).toBe(false);

    // Browser that actually transitions display keeps computed display === "block".
    resetToastMotionCacheForTests();
    window.getComputedStyle = (() => ({
      display: "block",
    })) as unknown as typeof window.getComputedStyle;

    expect(canTransitionDisplay()).toBe(true);
    expect(supportsTopLayerExit()).toBe(true);
  });

  it("completes exit transitions immediately when animations are empty or reduced-motion is set, and enforces 450ms failsafe", async () => {
    vi.useFakeTimers();

    const emptyEl = document.createElement("article");
    emptyEl.getAnimations = () => [];
    const onImmediate = vi.fn();
    runToastExitTransition(emptyEl, onImmediate);
    expect(onImmediate).toHaveBeenCalledTimes(1);

    // Active animation completes when `finished` resolves.
    let resolveFinished!: () => void;
    const finishedPromise = new Promise<void>((resolve) => {
      resolveFinished = resolve;
    });
    const animatedEl = document.createElement("article");
    animatedEl.getAnimations = () =>
      [{ finished: finishedPromise } as unknown as Animation];

    const onAnimated = vi.fn();
    runToastExitTransition(animatedEl, onAnimated);
    expect(onAnimated).not.toHaveBeenCalled();

    resolveFinished();
    await Promise.resolve();
    await Promise.resolve();
    expect(onAnimated).toHaveBeenCalledTimes(1);

    // Stalled animation hits 450ms failsafe.
    const stalledEl = document.createElement("article");
    stalledEl.getAnimations = () =>
      [{ finished: new Promise(() => undefined) } as unknown as Animation];
    const onFailsafe = vi.fn();
    runToastExitTransition(stalledEl, onFailsafe);
    vi.advanceTimersByTime(449);
    expect(onFailsafe).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(onFailsafe).toHaveBeenCalledTimes(1);

    // Reduced-motion short-circuits even if an animation is present.
    installMatchMediaMock({ "(prefers-reduced-motion: reduce)": true });
    const onReduced = vi.fn();
    runToastExitTransition(stalledEl, onReduced);
    expect(onReduced).toHaveBeenCalledTimes(1);
  });
});

describe("ToastHost & ToastCard", () => {
  let container: HTMLDivElement;
  let root: Root;
  let store: ToastStore;

  beforeEach(() => {
    (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
    document.body.innerHTML = "";
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    store = createToastStore();
    installMatchMediaMock();
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    store.dispose();
    document.body.innerHTML = "";
    vi.useRealTimers();
  });

  it("is SSR-safe and renders empty markup before hydration", () => {
    expect(EMPTY_TOAST_SNAPSHOT.items).toHaveLength(0);
    const html = renderToStaticMarkup(<ToastHost store={store} />);
    expect(html).toBe("");
  });

  it("renders unified DOM contract, attributes, technical details, WCAG 2.5.3 action label, and fallback live regions", async () => {
    await act(async () => {
      root.render(<ToastHost store={store} />);
    });

    // Centralized announcer is pre-mounted outside the viewport even with 0 toasts.
    const announcer = document.body.querySelector("[data-toast-announcer]");
    const viewport = document.body.querySelector<HTMLElement>(
      'section.fm-toast-viewport[role="region"][aria-label="Notifications"]',
    );
    expect(announcer).not.toBeNull();
    expect(viewport).not.toBeNull();
    expect(viewport?.contains(announcer)).toBe(false);
    expect(viewport?.getAttribute("data-popover-mode")).toBe("fallback");
    expect(viewport?.getAttribute("data-placement")).toBe("bottom-end");
    expect(viewport?.hidden).toBe(true);

    const onAction = vi.fn();
    await act(async () => {
      store.notify({
        id: "cmd-42",
        source: "command",
        variant: "error",
        title: "Simulation failed",
        description: "Stage 2 diverged",
        technical: "stderr: NaN in cell 4",
        commandId: "study.run",
        commandStatus: "failed",
        action: {
          label: "Review failure",
          altText: "Open stage recovery dialog",
          onClick: onAction,
        },
      });
    });

    expect(viewport?.hidden).toBe(false);
    const list = viewport?.querySelector('ul.fm-toast-list[role="list"]');
    const item = list?.querySelector("li.fm-toast-item");
    const card = item?.querySelector<HTMLElement>("article.fm-toast");
    expect(card).not.toBeNull();
    expect(card?.getAttribute("data-toast-id")).toBe("cmd-42");
    expect(card?.getAttribute("data-variant")).toBe("error");
    expect(card?.getAttribute("data-toast-source")).toBe("command");
    expect(card?.getAttribute("data-command-id")).toBe("study.run");
    expect(card?.getAttribute("data-command-status")).toBe("failed");
    expect(card?.getAttribute("data-expanded")).toBe("false");
    expect(card?.tabIndex).toBe(-1);

    // Individual cards MUST NOT carry live-region roles.
    expect(card?.getAttribute("role")).toBeNull();
    expect(card?.getAttribute("aria-live")).toBeNull();

    // Error announces assertively with visible text + "Actions available." (no technical dump or button labels).
    const assertive = announcer?.querySelector('[role="alert"][aria-live="assertive"]');
    const polite = announcer?.querySelector('[role="status"][aria-live="polite"]');
    expect(assertive?.textContent).toBe(
      "Simulation failed. Stage 2 diverged Actions available.",
    );
    expect(polite?.textContent).toBe("");
    expect(announcer?.querySelector("p")?.textContent).toBe(
      "Screen reader announcements",
    );

    // Action retains visible label per WCAG 2.5.3 and dismisses by default on click.
    const actionBtn = card?.querySelector<HTMLButtonElement>(".fm-toast__action");
    expect(actionBtn?.textContent).toBe("Review failure");
    expect(actionBtn?.getAttribute("aria-label")).toBe(
      "Review failure — Open stage recovery dialog",
    );

    await act(async () => {
      actionBtn?.click();
    });
    expect(onAction).toHaveBeenCalledTimes(1);
    expect(store.getSnapshot().items).toHaveLength(0);
  });

  it("uses document.ariaNotify exclusively when supported without populating fallback live regions", async () => {
    const ariaNotify = vi.fn();
    Object.defineProperty(document, "ariaNotify", {
      configurable: true,
      writable: true,
      value: ariaNotify,
    });

    try {
      await act(async () => {
        root.render(<ToastHost store={store} />);
      });

      await act(async () => {
        store.success("Mesh built", "1200 cells");
      });

      expect(ariaNotify).toHaveBeenCalledTimes(1);
      expect(ariaNotify).toHaveBeenCalledWith("Mesh built. 1200 cells");

      const announcer = document.body.querySelector("[data-toast-announcer]");
      expect(announcer?.querySelector('[role="status"]')?.textContent).toBe("");
      expect(announcer?.querySelector('[role="alert"]')?.textContent).toBe("");
    } finally {
      Reflect.deleteProperty(document, "ariaNotify");
    }
  });

  it("caps visible toasts (desktop 3, narrow 2) and renders overflow + Dismiss all", async () => {
    const mm = installMatchMediaMock({ "(max-width: 759px)": false });

    await act(async () => {
      root.render(<ToastHost store={store} />);
    });

    await act(async () => {
      store.info("One", undefined, { durationMs: null });
      store.info("Two", undefined, { durationMs: null });
      store.info("Three", undefined, { durationMs: null });
      store.info("Four", undefined, { durationMs: null });
      store.info("Five", undefined, { durationMs: null });
    });

    const viewport = document.body.querySelector(".fm-toast-viewport");
    expect(viewport?.getAttribute("data-placement")).toBe("bottom-end");
    expect(document.body.querySelectorAll(".fm-toast")).toHaveLength(3);
    expect(
      document.body.querySelector(".fm-toast-overflow__count")?.textContent,
    ).toBe("+2 more");

    // Switch to narrow (< 760px): placement flips to top and cap drops to 2.
    await act(async () => {
      mm.setMatches("(max-width: 759px)", true);
    });
    expect(viewport?.getAttribute("data-placement")).toBe("top");
    expect(document.body.querySelectorAll(".fm-toast")).toHaveLength(2);
    expect(
      document.body.querySelector(".fm-toast-overflow__count")?.textContent,
    ).toBe("+3 more");

    // Clicking Dismiss all clears all 5 records.
    const dismissAllBtn = document.body.querySelector<HTMLButtonElement>(
      ".fm-toast-overflow__dismiss-all",
    );
    await act(async () => {
      dismissAllBtn?.click();
    });
    expect(store.getSnapshot().items).toHaveLength(0);
    expect(document.body.querySelectorAll(".fm-toast")).toHaveLength(0);
  });

  it("never steals focus on open, dismisses via Escape without leaking, and restores focus cleanly", async () => {
    const trigger = document.createElement("button");
    trigger.type = "button";
    trigger.textContent = "Run";
    document.body.appendChild(trigger);
    trigger.focus();

    const windowKeydown = vi.fn();
    window.addEventListener("keydown", windowKeydown);

    try {
      await act(async () => {
        root.render(<ToastHost store={store} />);
      });

      await act(async () => {
        store.info("First", undefined, { durationMs: null });
        store.info("Second", undefined, { durationMs: null });
      });

      // Opening toasts must NEVER steal focus.
      expect(document.activeElement).toBe(trigger);

      // Focus the first toast's close button and press Escape -> moves focus to second toast's close button.
      const closeButtons = Array.from(
        document.body.querySelectorAll<HTMLButtonElement>(".fm-toast__close"),
      );
      expect(closeButtons).toHaveLength(2);
      await act(async () => {
        closeButtons[0]!.focus();
      });

      await act(async () => {
        closeButtons[0]!.dispatchEvent(
          new KeyboardEvent("keydown", {
            key: "Escape",
            bubbles: true,
            cancelable: true,
          }),
        );
      });

      expect(windowKeydown).not.toHaveBeenCalled();
      expect(document.body.querySelectorAll(".fm-toast")).toHaveLength(1);
      const remainingClose =
        document.body.querySelector<HTMLButtonElement>(".fm-toast__close");
      expect(document.activeElement).toBe(remainingClose);

      // Press Escape on the final toast -> restores focus to trigger.
      await act(async () => {
        remainingClose?.dispatchEvent(
          new KeyboardEvent("keydown", {
            key: "Escape",
            bubbles: true,
            cancelable: true,
          }),
        );
      });

      expect(document.body.querySelectorAll(".fm-toast")).toHaveLength(0);
      expect(document.activeElement).toBe(trigger);
    } finally {
      window.removeEventListener("keydown", windowKeydown);
    }
  });

  it("uses native popover='manual' when supported and defers hidePopover until exit animation finishes", async () => {
    const originalPopoverDescriptor = Object.getOwnPropertyDescriptor(
      HTMLElement.prototype,
      "popover",
    );
    const showPopover = vi.fn(function (this: HTMLElement) {
      this.setAttribute("data-mock-popover-open", "true");
    });
    const hidePopover = vi.fn(function (this: HTMLElement) {
      this.removeAttribute("data-mock-popover-open");
    });
    const originalMatches = HTMLElement.prototype.matches;

    Object.defineProperty(HTMLElement.prototype, "popover", {
      configurable: true,
      get() {
        return this.getAttribute("popover");
      },
      set(val: string | null) {
        if (val === null) this.removeAttribute("popover");
        else this.setAttribute("popover", val);
      },
    });
    (HTMLElement.prototype as unknown as Record<string, unknown>).showPopover =
      showPopover;
    (HTMLElement.prototype as unknown as Record<string, unknown>).hidePopover =
      hidePopover;
    HTMLElement.prototype.matches = function (selector: string) {
      if (selector === ":popover-open") {
        return this.hasAttribute("data-mock-popover-open");
      }
      return originalMatches.call(this, selector);
    };

    try {
      expect(supportsNativePopover()).toBe(true);

      await act(async () => {
        root.render(<ToastHost store={store} />);
      });

      const viewport = document.body.querySelector<HTMLElement>(
        ".fm-toast-viewport",
      );
      expect(viewport?.getAttribute("popover")).toBe("manual");
      expect(viewport?.getAttribute("data-popover-mode")).toBe("native");
      expect(showPopover).not.toHaveBeenCalled();

      await act(async () => {
        store.info("Animated toast", undefined, { durationMs: null });
      });
      expect(showPopover).toHaveBeenCalledTimes(1);

      const card = document.body.querySelector<HTMLElement>(".fm-toast");
      let resolveExit!: () => void;
      const exitPromise = new Promise<void>((resolve) => {
        resolveExit = resolve;
      });
      if (card) {
        card.getAnimations = () =>
          [{ finished: exitPromise } as unknown as Animation];
      }

      const closeBtn =
        document.body.querySelector<HTMLButtonElement>(".fm-toast__close");
      await act(async () => {
        closeBtn?.click();
      });

      // Card is in closing state; popover MUST stay open until transition finishes.
      expect(card?.hasAttribute("data-closing")).toBe(true);
      expect(hidePopover).not.toHaveBeenCalled();

      await act(async () => {
        resolveExit();
        await Promise.resolve();
        await Promise.resolve();
      });

      expect(hidePopover).toHaveBeenCalledTimes(1);
      expect(document.body.querySelectorAll(".fm-toast")).toHaveLength(0);
    } finally {
      if (originalPopoverDescriptor) {
        Object.defineProperty(
          HTMLElement.prototype,
          "popover",
          originalPopoverDescriptor,
        );
      } else {
        Reflect.deleteProperty(HTMLElement.prototype, "popover");
      }
      Reflect.deleteProperty(HTMLElement.prototype, "showPopover");
      Reflect.deleteProperty(HTMLElement.prototype, "hidePopover");
      HTMLElement.prototype.matches = originalMatches;
    }
  });

  it("suppresses toasts while a modal dialog is open via MutationObserver and restores on close", async () => {
    await act(async () => {
      root.render(<ToastHost store={store} />);
    });

    await act(async () => {
      store.info("Before modal", undefined, { durationMs: null });
    });
    expect(document.body.querySelectorAll(".fm-toast")).toHaveLength(1);

    const dialog = document.createElement("div");
    dialog.setAttribute("role", "dialog");
    dialog.setAttribute("aria-modal", "true");
    dialog.setAttribute("data-state", "open");

    await act(async () => {
      document.body.appendChild(dialog);
      await Promise.resolve();
    });

    expect(store.getSnapshot().modalSuppressed).toBe(true);
    expect(document.body.querySelectorAll(".fm-toast")).toHaveLength(0);

    await act(async () => {
      store.error("During modal", "Deferred error");
    });
    const assertive = document.body.querySelector(
      '[data-toast-announcer] [role="alert"]',
    );
    expect(assertive?.textContent).toBe("");

    await act(async () => {
      dialog.remove();
      await Promise.resolve();
    });

    expect(store.getSnapshot().modalSuppressed).toBe(false);
    expect(document.body.querySelectorAll(".fm-toast")).toHaveLength(2);
    expect(assertive?.textContent).toBe("During modal. Deferred error");
  });

  it("pauses timers when document visibilityState becomes hidden and resumes on visible", async () => {
    vi.useFakeTimers();
    let currentVisibility: DocumentVisibilityState = "visible";
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      get: () => currentVisibility,
    });

    try {
      await act(async () => {
        root.render(<ToastHost store={store} />);
      });

      await act(async () => {
        store.success("Visibility test");
      });

      await act(async () => {
        vi.advanceTimersByTime(1_000);
        currentVisibility = "hidden";
        document.dispatchEvent(new Event("visibilitychange"));
      });

      await act(async () => {
        vi.advanceTimersByTime(10_000);
      });
      expect(store.getSnapshot().items).toHaveLength(1);

      await act(async () => {
        currentVisibility = "visible";
        document.dispatchEvent(new Event("visibilitychange"));
      });

      await act(async () => {
        vi.advanceTimersByTime(2_999);
      });
      expect(store.getSnapshot().items).toHaveLength(1);

      await act(async () => {
        vi.advanceTimersByTime(1);
      });
      expect(store.getSnapshot().items).toHaveLength(0);
    } finally {
      Object.defineProperty(document, "visibilityState", {
        configurable: true,
        value: "visible",
      });
    }
  });

  it("shows Dismiss all when at least 2 toasts exist even with zero overflow, and pauses on card hover and details expansion", async () => {
    vi.useFakeTimers();

    await act(async () => {
      root.render(<ToastHost store={store} />);
    });

    await act(async () => {
      store.success("First", undefined, { technical: "trace-1" });
      store.info("Second", undefined, { durationMs: null });
    });

    // 2 visible items (<= desktop cap 3): overflow count hidden, Dismiss all visible.
    expect(document.body.querySelector(".fm-toast-overflow__count")).toBeNull();
    expect(
      document.body.querySelector(".fm-toast-overflow__dismiss-all")?.textContent,
    ).toBe("Dismiss all");

    const firstCard = document.body.querySelector<HTMLElement>(
      '.fm-toast[data-variant="success"]',
    );
    expect(firstCard).not.toBeNull();

    // Hover pauses the 4000ms timer after 1500ms (React 19 synthesizes onPointerEnter/Leave from pointerover/pointerout).
    await act(async () => {
      vi.advanceTimersByTime(1_500);
      firstCard?.dispatchEvent(
        new MouseEvent("pointerover", { bubbles: true }),
      );
    });

    await act(async () => {
      vi.advanceTimersByTime(10_000);
    });
    expect(document.body.querySelectorAll(".fm-toast")).toHaveLength(2);

    // Expanding <details> keeps the timer paused even after pointer leaves.
    const details = firstCard?.querySelector<HTMLDetailsElement>(
      "details.fm-toast__technical",
    );
    expect(details).not.toBeNull();
    await act(async () => {
      if (details) {
        details.open = true;
        details.dispatchEvent(new Event("toggle"));
      }
      firstCard?.dispatchEvent(
        new MouseEvent("pointerout", { bubbles: true }),
      );
    });
    expect(firstCard?.getAttribute("data-expanded")).toBe("true");

    await act(async () => {
      vi.advanceTimersByTime(10_000);
    });
    expect(document.body.querySelectorAll(".fm-toast")).toHaveLength(2);

    // Collapsing <details> resumes remaining 2500ms.
    await act(async () => {
      if (details) {
        details.open = false;
        details.dispatchEvent(new Event("toggle"));
      }
    });
    expect(firstCard?.getAttribute("data-expanded")).toBe("false");

    await act(async () => {
      vi.advanceTimersByTime(2_499);
    });
    expect(document.body.querySelectorAll(".fm-toast")).toHaveLength(2);

    await act(async () => {
      vi.advanceTimersByTime(1);
    });
    expect(document.body.querySelectorAll(".fm-toast")).toHaveLength(1);
  });

  it("clears and reinserts fallback live-region text on repeated identical announcements", async () => {
    const rafCallbacks: FrameRequestCallback[] = [];
    const originalRaf = window.requestAnimationFrame;
    const originalCancelRaf = window.cancelAnimationFrame;
    window.requestAnimationFrame = vi.fn((cb: FrameRequestCallback) => {
      rafCallbacks.push(cb);
      return rafCallbacks.length;
    });
    window.cancelAnimationFrame = vi.fn();

    try {
      await act(async () => {
        root.render(<ToastHost store={store} />);
      });

      await act(async () => {
        store.info("Saved checkpoint");
      });
      const polite = document.body.querySelector(
        '[data-toast-announcer] [role="status"]',
      );
      expect(polite?.textContent).toBe("Saved checkpoint");

      // Repeating identical announcement clears immediately, then reinserts on next animation frame.
      await act(async () => {
        store.info("Saved checkpoint");
      });
      expect(polite?.textContent).toBe("");
      expect(rafCallbacks).toHaveLength(1);

      await act(async () => {
        rafCallbacks[0]!(16);
      });
      expect(polite?.textContent).toBe("Saved checkpoint");
    } finally {
      window.requestAnimationFrame = originalRaf;
      window.cancelAnimationFrame = originalCancelRaf;
    }
  });

  it("mounts safely when document.querySelector, window.matchMedia, and document.visibilityState are absent", async () => {
    const originalQuerySelector = document.querySelector;
    const originalQuerySelectorAll = document.querySelectorAll;
    const originalMatchMedia = window.matchMedia;
    const originalVisibilityDesc = Object.getOwnPropertyDescriptor(
      Document.prototype,
      "visibilityState",
    );

    Object.defineProperty(document, "querySelector", {
      configurable: true,
      value: undefined,
    });
    Object.defineProperty(document, "querySelectorAll", {
      configurable: true,
      value: undefined,
    });
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      value: undefined,
    });
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      value: undefined,
    });

    try {
      await act(async () => {
        root.render(<ToastHost store={store} />);
      });
      await act(async () => {
        store.info("Minimal DOM toast", undefined, { durationMs: null });
      });
      expect(store.getSnapshot().items).toHaveLength(1);
    } finally {
      Object.defineProperty(document, "querySelector", {
        configurable: true,
        value: originalQuerySelector,
      });
      Object.defineProperty(document, "querySelectorAll", {
        configurable: true,
        value: originalQuerySelectorAll,
      });
      Object.defineProperty(window, "matchMedia", {
        configurable: true,
        value: originalMatchMedia,
      });
      if (originalVisibilityDesc) {
        Object.defineProperty(document, "visibilityState", originalVisibilityDesc);
      } else {
        Reflect.deleteProperty(document, "visibilityState");
      }
    }
  });

  it("suppresses toasts for Radix modal Dialog/Sheet/Command Palette (without aria-modal) while ignoring non-modal Popovers", async () => {
    await act(async () => {
      root.render(<ToastHost store={store} />);
    });

    await act(async () => {
      store.info("Visible toast", undefined, { durationMs: null });
    });
    expect(document.body.querySelectorAll(".fm-toast")).toHaveLength(1);

    // 1. Non-modal Radix popover (`role="dialog" data-state="open"`, NO overlay / NO inert markers) must NOT suppress.
    const nonModalPopover = document.createElement("div");
    nonModalPopover.setAttribute("role", "dialog");
    nonModalPopover.setAttribute("data-state", "open");
    nonModalPopover.setAttribute("data-slot", "popover-content");
    await act(async () => {
      document.body.appendChild(nonModalPopover);
      await Promise.resolve();
    });
    expect(store.getSnapshot().modalSuppressed).toBe(false);
    expect(document.body.querySelectorAll(".fm-toast")).toHaveLength(1);
    nonModalPopover.remove();

    // 2. Radix Command Palette / Dialog (`role="dialog" data-state="open"` WITHOUT aria-modal + overlay + body[data-scroll-locked]).
    const overlay = document.createElement("div");
    overlay.className = "fm-command-palette__overlay";
    overlay.setAttribute("data-state", "open");
    const radixDialog = document.createElement("div");
    radixDialog.setAttribute("role", "dialog");
    radixDialog.setAttribute("data-state", "open");
    await act(async () => {
      document.body.setAttribute("data-scroll-locked", "1");
      document.body.appendChild(overlay);
      document.body.appendChild(radixDialog);
      await Promise.resolve();
    });
    expect(store.getSnapshot().modalSuppressed).toBe(true);
    expect(document.body.querySelectorAll(".fm-toast")).toHaveLength(0);

    // Closing the Radix modal restores toasts.
    await act(async () => {
      overlay.remove();
      radixDialog.remove();
      document.body.removeAttribute("data-scroll-locked");
      await Promise.resolve();
    });
    expect(store.getSnapshot().modalSuppressed).toBe(false);
    expect(document.body.querySelectorAll(".fm-toast")).toHaveLength(1);

    // 3. Radix Sheet overlay (`data-slot="sheet-overlay"`) also triggers suppression cleanly.
    const sheetOverlay = document.createElement("div");
    sheetOverlay.setAttribute("data-slot", "sheet-overlay");
    sheetOverlay.setAttribute("data-state", "open");
    const sheetDialog = document.createElement("div");
    sheetDialog.setAttribute("role", "dialog");
    sheetDialog.setAttribute("data-state", "open");
    await act(async () => {
      document.body.appendChild(sheetOverlay);
      document.body.appendChild(sheetDialog);
      await Promise.resolve();
    });
    expect(store.getSnapshot().modalSuppressed).toBe(true);

    await act(async () => {
      sheetOverlay.remove();
      sheetDialog.remove();
      await Promise.resolve();
    });
    expect(store.getSnapshot().modalSuppressed).toBe(false);
  });

  it("does not delete a toast revived mid-exit or re-closed with a newer closing sequence", async () => {
    await act(async () => {
      root.render(<ToastHost store={store} />);
    });

    await act(async () => {
      store.notify({
        id: "cmd-race",
        source: "command",
        variant: "info",
        title: "Build mesh",
        durationMs: null,
      });
    });

    const card = document.body.querySelector<HTMLElement>(
      '.fm-toast[data-toast-id="cmd-race"]',
    );
    expect(card).not.toBeNull();

    let resolveClose1!: () => void;
    const close1Promise = new Promise<void>((resolve) => {
      resolveClose1 = resolve;
    });
    if (card) {
      card.getAnimations = () =>
        [{ finished: close1Promise } as unknown as Animation];
    }

    // Start close #1.
    await act(async () => {
      store.beginDismiss("cmd-race");
    });
    expect(store.getSnapshot().items[0]?.closing).toBe(true);

    // Revive while close #1 is in flight AND close #1's cancelled transition resolves immediately.
    await act(async () => {
      store.notify({
        id: "cmd-race",
        source: "command",
        variant: "info",
        title: "Build mesh",
        durationMs: null,
      });
      resolveClose1();
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(store.getSnapshot().items).toHaveLength(1);
    expect(store.getSnapshot().items[0]?.closing).toBe(false);
    expect(store.getSnapshot().items[0]?.repeatCount).toBe(2);

    // Now test close #1 -> revive -> close #2: stale close #2a promise must not finish close #2b.
    let resolveClose2a!: () => void;
    const close2aPromise = new Promise<void>((resolve) => {
      resolveClose2a = resolve;
    });
    let resolveClose2b!: () => void;
    const close2bPromise = new Promise<void>((resolve) => {
      resolveClose2b = resolve;
    });
    let callCount = 0;
    if (card) {
      card.getAnimations = () => {
        callCount += 1;
        return [
          {
            finished: callCount === 1 ? close2aPromise : close2bPromise,
          } as unknown as Animation,
        ];
      };
    }

    await act(async () => {
      store.beginDismiss("cmd-race");
    });
    await act(async () => {
      store.notify({
        id: "cmd-race",
        source: "command",
        variant: "info",
        title: "Build mesh",
        durationMs: null,
      });
      store.beginDismiss("cmd-race");
    });

    // Resolving stale close #2a must NOT remove the card while close #2b is active.
    await act(async () => {
      resolveClose2a();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(store.getSnapshot().items).toHaveLength(1);
    expect(store.getSnapshot().items[0]?.closing).toBe(true);

    // Resolving close #2b removes the card cleanly.
    await act(async () => {
      resolveClose2b();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(store.getSnapshot().items).toHaveLength(0);
  });

  it("handles new announcements arriving mid-repeat rAF without corrupting live regions and never replays cleared announcements on remount", async () => {
    const rafCallbacks = new Map<number, FrameRequestCallback>();
    let rafId = 0;
    const originalRaf = window.requestAnimationFrame;
    const originalCancelRaf = window.cancelAnimationFrame;
    window.requestAnimationFrame = vi.fn((cb: FrameRequestCallback) => {
      rafId += 1;
      rafCallbacks.set(rafId, cb);
      return rafId;
    });
    window.cancelAnimationFrame = vi.fn((id: number) => {
      rafCallbacks.delete(id);
    });

    try {
      await act(async () => {
        root.render(<ToastHost store={store} />);
      });

      const polite = document.body.querySelector(
        '[data-toast-announcer] [role="status"]',
      );

      await act(async () => {
        store.info("Repeated message", undefined, { durationMs: null });
      });
      expect(polite?.textContent).toBe("Repeated message");

      // Trigger identical repeat (schedules rAF clear+reinsert), then supersede BEFORE rAF runs.
      await act(async () => {
        store.info("Repeated message", undefined, { durationMs: null });
      });
      expect(polite?.textContent).toBe("");
      expect(rafCallbacks.size).toBe(1);

      await act(async () => {
        store.info("Superseding message", undefined, { durationMs: null });
      });
      // Prior rAF cancelled and new message rendered directly without corrupting DOM.
      expect(rafCallbacks.size).toBe(0);
      expect(polite?.textContent).toBe("Superseding message");

      // Dismissing all clears live regions and removes context heading.
      await act(async () => {
        store.dismissAll();
      });
      expect(polite?.textContent).toBe("");
      expect(
        document.body.querySelector("[data-toast-announcer] p"),
      ).toBeNull();

      // Unmount and remount with native ariaNotify must NOT replay cleared announcements.
      const ariaNotify = vi.fn();
      Object.defineProperty(document, "ariaNotify", {
        configurable: true,
        writable: true,
        value: ariaNotify,
      });
      try {
        await act(async () => {
          root.unmount();
        });
        root = createRoot(container);
        await act(async () => {
          root.render(<ToastHost store={store} />);
        });
        expect(ariaNotify).not.toHaveBeenCalled();
      } finally {
        Reflect.deleteProperty(document, "ariaNotify");
      }
    } finally {
      window.requestAnimationFrame = originalRaf;
      window.cancelAnimationFrame = originalCancelRaf;
    }
  });

  it("hides native top-layer popover when Radix Select marks viewport aria-hidden / scroll-locks body, and restores on close with zero duplicate speech", async () => {
    const popoverMock = installNativePopoverMock();
    const ariaNotify = vi.fn();
    Object.defineProperty(document, "ariaNotify", {
      configurable: true,
      writable: true,
      value: ariaNotify,
    });

    try {
      await act(async () => {
        root.render(<ToastHost store={store} />);
      });

      const viewport = document.body.querySelector<HTMLElement>(
        ".fm-toast-viewport",
      );
      expect(viewport).not.toBeNull();
      // ToastHost must never stamp aria-hidden/data-aria-hidden/inert on the viewport itself.
      expect(viewport?.hasAttribute("aria-hidden")).toBe(false);
      expect(viewport?.hasAttribute("data-aria-hidden")).toBe(false);
      expect(viewport?.hasAttribute("inert")).toBe(false);

      await act(async () => {
        store.error(
          "Resource load failed",
          "Runtime resource request failed.",
          { source: "resource" },
        );
      });

      expect(popoverMock.showPopover).toHaveBeenCalledTimes(1);
      expect(viewport?.matches(":popover-open")).toBe(true);
      expect(ariaNotify).toHaveBeenCalledTimes(1);
      const seqBeforeSelect = store.getSnapshot().announcement?.seq;

      // Simulate Radix <Select> opening: hideOthers() stamps aria-hidden + data-aria-hidden
      // on .fm-toast-viewport, RemoveScroll locks body scroll, and listbox portal mounts.
      const selectWrapper = document.createElement("div");
      selectWrapper.setAttribute("data-radix-popper-content-wrapper", "");
      const selectListbox = document.createElement("div");
      selectListbox.setAttribute("role", "listbox");
      selectListbox.setAttribute("data-state", "open");
      selectListbox.setAttribute("data-slot", "select-content");
      selectWrapper.appendChild(selectListbox);

      await act(async () => {
        viewport?.setAttribute("aria-hidden", "true");
        viewport?.setAttribute("data-aria-hidden", "true");
        document.body.setAttribute("data-scroll-locked", "1");
        document.body.appendChild(selectWrapper);
        await Promise.resolve();
      });

      expect(store.getSnapshot().modalSuppressed).toBe(true);
      expect(popoverMock.hidePopover).toHaveBeenCalledTimes(1);
      expect(viewport?.matches(":popover-open")).toBe(false);
      expect(document.body.querySelectorAll(".fm-toast")).toHaveLength(0);

      // Closing Radix <Select> removes hideOthers/scroll-lock and restores top-layer toast
      // without re-announcing existing toasts.
      await act(async () => {
        selectWrapper.remove();
        document.body.removeAttribute("data-scroll-locked");
        viewport?.removeAttribute("aria-hidden");
        viewport?.removeAttribute("data-aria-hidden");
        await Promise.resolve();
      });

      expect(store.getSnapshot().modalSuppressed).toBe(false);
      expect(popoverMock.showPopover).toHaveBeenCalledTimes(2);
      expect(viewport?.matches(":popover-open")).toBe(true);
      expect(document.body.querySelectorAll(".fm-toast")).toHaveLength(1);
      expect(ariaNotify).toHaveBeenCalledTimes(1);
      expect(store.getSnapshot().announcement?.seq).toBe(seqBeforeSelect);
    } finally {
      Reflect.deleteProperty(document, "ariaNotify");
      popoverMock.restore();
    }
  });

  it("suppresses top-layer toasts for Radix DropdownMenu / ContextMenu hideOthers, inert viewports, and scroll-locked popups, without replaying fallback live regions", async () => {
    const popoverMock = installNativePopoverMock();

    try {
      await act(async () => {
        root.render(<ToastHost store={store} />);
      });

      const viewport = document.body.querySelector<HTMLElement>(
        ".fm-toast-viewport",
      );
      expect(viewport).not.toBeNull();

      await act(async () => {
        store.error("Solver failed", "Diverged", { source: "command" });
      });
      const assertive = document.body.querySelector(
        '[data-toast-announcer] [role="alert"]',
      );
      expect(assertive?.textContent).toBe("Solver failed. Diverged");
      const seqBefore = store.getSnapshot().announcement?.seq;

      // 1. Radix DropdownMenu / ContextMenu with hideOthers() + body[data-scroll-locked] + [role="menu"][data-state="open"].
      const menuWrapper = document.createElement("div");
      menuWrapper.setAttribute("data-radix-popper-content-wrapper", "");
      const menu = document.createElement("div");
      menu.setAttribute("role", "menu");
      menu.setAttribute("data-state", "open");
      menu.setAttribute("data-slot", "dropdown-menu-content");
      menuWrapper.appendChild(menu);

      await act(async () => {
        viewport?.setAttribute("aria-hidden", "true");
        viewport?.setAttribute("data-aria-hidden", "true");
        document.body.setAttribute("data-scroll-locked", "1");
        document.body.appendChild(menuWrapper);
        await Promise.resolve();
      });
      expect(store.getSnapshot().modalSuppressed).toBe(true);
      expect(viewport?.matches(":popover-open")).toBe(false);

      await act(async () => {
        menuWrapper.remove();
        document.body.removeAttribute("data-scroll-locked");
        viewport?.removeAttribute("aria-hidden");
        viewport?.removeAttribute("data-aria-hidden");
        await Promise.resolve();
      });
      expect(store.getSnapshot().modalSuppressed).toBe(false);
      expect(viewport?.matches(":popover-open")).toBe(true);
      expect(store.getSnapshot().announcement?.seq).toBe(seqBefore);
      expect(assertive?.textContent).toBe("Solver failed. Diverged");

      // 2. ContextMenu / modal layer setting `inert` on .fm-toast-viewport directly (e.g. inertOthers()).
      await act(async () => {
        viewport?.setAttribute("inert", "");
        await Promise.resolve();
      });
      expect(store.getSnapshot().modalSuppressed).toBe(true);
      expect(viewport?.matches(":popover-open")).toBe(false);

      await act(async () => {
        viewport?.removeAttribute("inert");
        await Promise.resolve();
      });
      expect(store.getSnapshot().modalSuppressed).toBe(false);
      expect(viewport?.matches(":popover-open")).toBe(true);

      // 3. Defense-in-depth: body[data-scroll-locked] + open [role="menu"][data-state="open"]
      // suppresses even if aria-hidden has not been stamped onto the viewport yet.
      const contextMenu = document.createElement("div");
      contextMenu.setAttribute("role", "menu");
      contextMenu.setAttribute("data-state", "open");
      contextMenu.setAttribute("data-slot", "context-menu-content");

      await act(async () => {
        document.body.setAttribute("data-scroll-locked", "1");
        document.body.appendChild(contextMenu);
        await Promise.resolve();
      });
      expect(store.getSnapshot().modalSuppressed).toBe(true);
      expect(viewport?.matches(":popover-open")).toBe(false);

      await act(async () => {
        contextMenu.remove();
        document.body.removeAttribute("data-scroll-locked");
        await Promise.resolve();
      });
      expect(store.getSnapshot().modalSuppressed).toBe(false);
      expect(viewport?.matches(":popover-open")).toBe(true);
      expect(store.getSnapshot().announcement?.seq).toBe(seqBefore);
    } finally {
      popoverMock.restore();
    }
  });

  it("keeps top-layer toasts unsuppressed for non-modal Popovers, HoverCards, and Tooltips", async () => {
    const popoverMock = installNativePopoverMock();

    try {
      await act(async () => {
        root.render(<ToastHost store={store} />);
      });

      const viewport = document.body.querySelector<HTMLElement>(
        ".fm-toast-viewport",
      );
      await act(async () => {
        store.info("Background info", undefined, { durationMs: null });
      });
      expect(viewport?.matches(":popover-open")).toBe(true);

      // 1. Non-modal Radix Popover inside [data-radix-popper-content-wrapper] (no scroll lock, no aria-hidden).
      const popoverWrapper = document.createElement("div");
      popoverWrapper.setAttribute("data-radix-popper-content-wrapper", "");
      const popoverContent = document.createElement("div");
      popoverContent.setAttribute("role", "dialog");
      popoverContent.setAttribute("data-state", "open");
      popoverContent.setAttribute("data-slot", "popover-content");
      popoverWrapper.appendChild(popoverContent);

      // 2. Non-modal Radix Tooltip inside [data-radix-popper-content-wrapper].
      const tooltipWrapper = document.createElement("div");
      tooltipWrapper.setAttribute("data-radix-popper-content-wrapper", "");
      const tooltipContent = document.createElement("div");
      tooltipContent.setAttribute("data-state", "delayed-open");
      tooltipContent.setAttribute("data-slot", "tooltip-content");
      const tooltipRole = document.createElement("span");
      tooltipRole.setAttribute("role", "tooltip");
      tooltipRole.textContent = "Hint";
      tooltipContent.appendChild(tooltipRole);
      tooltipWrapper.appendChild(tooltipContent);

      // 3. Non-modal HoverCard inside [data-radix-popper-content-wrapper].
      const hoverWrapper = document.createElement("div");
      hoverWrapper.setAttribute("data-radix-popper-content-wrapper", "");
      const hoverContent = document.createElement("div");
      hoverContent.setAttribute("role", "dialog");
      hoverContent.setAttribute("data-state", "open");
      hoverContent.setAttribute("data-slot", "hover-card-content");
      hoverWrapper.appendChild(hoverContent);

      await act(async () => {
        document.body.appendChild(popoverWrapper);
        document.body.appendChild(tooltipWrapper);
        document.body.appendChild(hoverWrapper);
        await Promise.resolve();
      });

      expect(detectActiveModalDialog(document, viewport)).toBe(false);
      expect(detectActiveModalDialog(document)).toBe(false);
      expect(store.getSnapshot().modalSuppressed).toBe(false);
      expect(viewport?.matches(":popover-open")).toBe(true);
      expect(document.body.querySelectorAll(".fm-toast")).toHaveLength(1);
      expect(popoverMock.hidePopover).not.toHaveBeenCalled();

      popoverWrapper.remove();
      tooltipWrapper.remove();
      hoverWrapper.remove();
    } finally {
      popoverMock.restore();
    }
  });
});
