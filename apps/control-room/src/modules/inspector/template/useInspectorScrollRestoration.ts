"use client";

import { useLayoutEffect, type RefObject } from "react";

const STORAGE_KEY = "fullmag.inspector.scroll.v1";

function readPosition(target: string): number {
  try {
    const saved = JSON.parse(window.sessionStorage.getItem(STORAGE_KEY) ?? "null");
    if (saved?.target === target && Number.isFinite(saved.top) && saved.top > 0) return saved.top;
  } catch {
    // Storage can be blocked or contain a stale layout.
  }
  return 0;
}

/** One position per browser tab, scoped to the confirmed selection and mode. */
export function useInspectorScrollRestoration(
  ref: RefObject<HTMLDivElement | null>,
  target: string | null,
) {
  useLayoutEffect(() => {
    const node = ref.current;
    if (!node || !target) return;

    const top = readPosition(target);
    let observer: ResizeObserver | undefined;
    const stop = () => {
      observer?.disconnect();
      observer = undefined;
      node.removeEventListener("wheel", stop);
      node.removeEventListener("pointerdown", stop);
      node.removeEventListener("keydown", stop);
    };
    const restore = () => {
      node.scrollTop = top;
      if (Math.abs(node.scrollTop - top) < 1) stop();
    };

    if (top > 0) {
      // Lazy sections and the compact header can change the scroll range after mount.
      if (typeof ResizeObserver !== "undefined" && node.firstElementChild) {
        observer = new ResizeObserver(restore);
        observer.observe(node.firstElementChild);
        observer.observe(node);
        node.addEventListener("wheel", stop, { passive: true });
        node.addEventListener("pointerdown", stop);
        node.addEventListener("keydown", stop);
      }
    }
    // A session or mode change can reuse the same scroller. Apply zero on a cache miss too.
    restore();

    const save = () => {
      // A StrictMode remount or a second F5 can happen while the body is
      // still too short. Preserve the requested position until it settles.
      if (observer) return;
      try {
        window.sessionStorage.setItem(STORAGE_KEY, JSON.stringify({ target, top: node.scrollTop }));
      } catch {
        // Scrolling still works when storage is unavailable or full.
      }
    };
    window.addEventListener("pagehide", save);
    return () => {
      window.removeEventListener("pagehide", save);
      save();
      stop();
    };
  }, [ref, target]);
}
