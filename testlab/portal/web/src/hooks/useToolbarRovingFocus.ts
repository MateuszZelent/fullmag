import {
  useCallback,
  useLayoutEffect,
  type DependencyList,
  type KeyboardEvent as ReactKeyboardEvent,
  type RefObject,
} from "react";

const ARROW_KEY_OWNERS =
  "input, textarea, select, [role='slider'], [role='menu'], [role='menuitem']";

export interface ToolbarRovingFocusOptions {
  itemSelector?: string;
  orientation?: "horizontal" | "vertical";
  activateOnFocus?: boolean;
  deps?: DependencyList;
}

function getToolbarItems(toolbar: HTMLElement, itemSelector: string): HTMLElement[] {
  return Array.from(toolbar.querySelectorAll<HTMLElement>(itemSelector)).filter(
    (item) => item.closest("[role='toolbar'], [role='tablist']") === toolbar,
  );
}

/**
 * WAI-ARIA toolbar roving keyboard focus matching Fullmag Control Room's
 * `useToolbarRovingFocus`: single tab stop, ArrowUp/ArrowDown (or Left/Right)
 * with wrap-around across zone dividers, Home/End jumps.
 */
export function useToolbarRovingFocus<T extends HTMLElement = HTMLDivElement>(
  ref: RefObject<T | null>,
  {
    itemSelector = "button:not(:disabled)",
    orientation = "vertical",
    activateOnFocus = false,
    deps = [],
  }: ToolbarRovingFocusOptions = {},
): (event: ReactKeyboardEvent<T>) => void {
  useLayoutEffect(() => {
    const toolbar = ref.current;
    if (!toolbar) return;
    const items = getToolbarItems(toolbar, itemSelector);
    if (items.length === 0) return;

    const focused = items.find((item) => item.contains(document.activeElement));
    const current =
      focused ??
      items.find(
        (item) =>
          item.getAttribute("aria-pressed") === "true" ||
          item.getAttribute("aria-selected") === "true" ||
          item.getAttribute("aria-expanded") === "true",
      ) ??
      items.find((item) => item.tabIndex === 0) ??
      items[0];
    for (const item of items) {
      item.tabIndex = item === current ? 0 : -1;
    }

    const rememberFocus = (event: FocusEvent): void => {
      const target = event.target;
      if (!(target instanceof HTMLElement)) return;
      const active = getToolbarItems(toolbar, itemSelector);
      if (!active.includes(target)) return;
      for (const item of active) {
        item.tabIndex = item === target ? 0 : -1;
      }
    };

    toolbar.addEventListener("focusin", rememberFocus);
    return () => toolbar.removeEventListener("focusin", rememberFocus);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [ref, itemSelector, ...deps]);

  return useCallback(
    (event: ReactKeyboardEvent<T>) => {
      const target = event.target;
      if (event.altKey || event.ctrlKey || event.metaKey || !(target instanceof Element) || target.closest(ARROW_KEY_OWNERS)) return;
      const items = getToolbarItems(event.currentTarget, itemSelector);
      const currentIndex = items.findIndex((item) => item === target || item.contains(target));
      if (currentIndex < 0) return;

      const next = orientation === "vertical" ? "ArrowDown" : "ArrowRight";
      const prev = orientation === "vertical" ? "ArrowUp" : "ArrowLeft";
      let nextIndex: number | undefined;
      if (event.key === next) nextIndex = (currentIndex + 1) % items.length;
      else if (event.key === prev) nextIndex = (currentIndex - 1 + items.length) % items.length;
      else if (event.key === "Home") nextIndex = 0;
      else if (event.key === "End") nextIndex = items.length - 1;
      if (nextIndex === undefined) return;

      event.preventDefault();
      items.forEach((item, index) => {
        item.tabIndex = index === nextIndex ? 0 : -1;
      });
      items[nextIndex]?.focus();
      if (activateOnFocus) items[nextIndex]?.click();
    },
    [activateOnFocus, itemSelector, orientation],
  );
}
