// @vitest-environment jsdom
import { act, StrictMode, useRef } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { useInspectorScrollRestoration } from "./useInspectorScrollRestoration";

function Panel({ target = "mesh" }: { target?: string }) {
  const ref = useRef<HTMLDivElement>(null);
  useInspectorScrollRestoration(ref, target);
  return <div ref={ref}><div /></div>;
}

const container = document.createElement("div");
let root: ReturnType<typeof createRoot>;
let resize: () => void;
let limit = 1000;

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("ResizeObserver", class {
    constructor(callback: () => void) { resize = callback; }
    observe() {}
    disconnect() { resize = () => {}; }
  });
  const positions = new WeakMap<Element, number>();
  vi.spyOn(Element.prototype, "scrollTop", "get").mockImplementation(function (this: Element) {
    return positions.get(this) ?? 0;
  });
  vi.spyOn(Element.prototype, "scrollTop", "set").mockImplementation(function (this: Element, top) {
    positions.set(this, Math.min(top, limit));
  });
  limit = 1000;
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  window.sessionStorage.clear();
});

function mount() {
  act(() => root.render(<StrictMode><Panel /></StrictMode>));
  return container.firstElementChild!;
}

it.each([false, true])("waits for lazy content unless the user scrolls first (user scroll %s)", (interrupted) => {
  const initial = mount();
  initial.scrollTop = 500;
  window.dispatchEvent(new Event("pagehide"));
  // A browser reload discards the old document without unmounting its React tree.
  const snapshot = Object.entries(window.sessionStorage);
  act(() => root.render(null));
  window.sessionStorage.clear();
  for (const [key, value] of snapshot) window.sessionStorage.setItem(key, value);

  limit = 80;
  const panel = mount();
  expect(panel.scrollTop).toBe(80);
  if (interrupted) {
    panel.dispatchEvent(new WheelEvent("wheel"));
    panel.scrollTop = 42;
  }
  limit = 1000;
  resize();
  expect(panel.scrollTop).toBe(interrupted ? 42 : 500);
  panel.scrollTop = 100;
  resize();
  expect(panel.scrollTop).toBe(100);
});

it("does not carry a scroll offset into a different session or tab on the same DOM node", () => {
  const show = (target: string) => {
    act(() => root.render(<Panel target={target} />));
    return container.firstElementChild!;
  };
  const panel = show("session-a/mesh/build");
  panel.scrollTop = 500;
  expect(show("session-b/mesh/build")).toBe(panel);
  expect(panel.scrollTop).toBe(0);
  panel.scrollTop = 230;
  expect(show("session-b/mesh/history")).toBe(panel);
  expect(panel.scrollTop).toBe(0);
  panel.scrollTop = 75;
  expect(show("session-b/mesh/history").scrollTop).toBe(75);
});

it("keeps the Inspector usable when the browser blocks storage", () => {
  vi.spyOn(window, "sessionStorage", "get").mockImplementation(() => { throw new DOMException(); });
  const panel = mount();
  panel.scrollTop = 240;
  window.dispatchEvent(new Event("pagehide"));
  expect(panel.scrollTop).toBe(240);
});
