import { useEffect, useState } from "react";

/**
 * Returns a monotonically increasing revision counter that increments whenever
 * the document theme (`data-theme` / `class` on `<html>`) or the system color
 * scheme changes. Canvas2D renderers include this value in their `useEffect`
 * dependency arrays so computed CSS tokens are re-read and painted immediately.
 */
export function useThemeRevision(): number {
  const [revision, setRevision] = useState(0);

  useEffect(() => {
    if (typeof document === "undefined") return;
    const bump = () => setRevision((prev) => prev + 1);

    const observer = new MutationObserver(bump);
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-theme", "class", "style"],
    });

    const media =
      typeof window !== "undefined" && typeof window.matchMedia === "function"
        ? window.matchMedia("(prefers-color-scheme: dark)")
        : null;
    media?.addEventListener?.("change", bump);

    return () => {
      observer.disconnect();
      media?.removeEventListener?.("change", bump);
    };
  }, []);

  return revision;
}
