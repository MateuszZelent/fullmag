"use client";

import { useEffect, useEffectEvent, useRef, useSyncExternalStore } from "react";

import { useInstanceTabHidden } from "@/kernel/layout/instanceTabVisibility";

function subscribeToForeground(notify: () => void): () => void {
  document.addEventListener("visibilitychange", notify);
  window.addEventListener("focus", notify);
  window.addEventListener("blur", notify);
  return () => {
    document.removeEventListener("visibilitychange", notify);
    window.removeEventListener("focus", notify);
    window.removeEventListener("blur", notify);
  };
}

function isForeground(): boolean {
  return !document.hidden && (typeof document.hasFocus !== "function" || document.hasFocus());
}

export function useComputeForeground(): boolean {
  const hidden = useInstanceTabHidden();
  const focused = useSyncExternalStore(subscribeToForeground, isForeground, () => true);
  return focused && !hidden;
}

/** The summary meter is visible even with the details dialog closed. */
export function useComputeSamplingDelay(details: boolean): number {
  const active = useComputeForeground();
  if (!active) return 0;
  return details ? 5_000 : 15_000;
}

/** Resources own the first load. Only resume and opening details need an immediate refresh. */
export function useComputeRefresh(delay: number, sample: (resuming: boolean) => void): void {
  const refresh = useEffectEvent(sample);
  const lastDelay = useRef(delay);
  useEffect(() => {
    const previous = lastDelay.current;
    lastDelay.current = delay;
    if (delay === 0) return;

    const resuming = previous === 0 || previous > delay;
    let timer: number;
    const tick = (immediate: boolean) => {
      refresh(immediate);
      timer = window.setTimeout(() => tick(false), delay);
    };
    timer = window.setTimeout(() => tick(resuming), resuming ? 0 : delay);
    return () => window.clearTimeout(timer);
  }, [delay]);
}
