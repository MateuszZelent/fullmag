export type EigenmodeListNavigationKey = "ArrowDown" | "ArrowRight" | "ArrowUp" | "ArrowLeft" | "Home" | "End";

export interface EigenmodePageWindow {
  readonly pageIndex: number;
  readonly pageCount: number;
  readonly start: number;
  readonly end: number;
}

export function getEigenmodePageWindow(
  itemCount: number,
  requestedPageIndex: number,
  pageSize: number,
): EigenmodePageWindow {
  const size = Number.isFinite(pageSize) ? Math.max(1, Math.floor(pageSize)) : 1;
  const count = Math.max(0, Math.floor(itemCount));
  const pageCount = Math.max(1, Math.ceil(count / size));
  const pageIndex = Number.isFinite(requestedPageIndex)
    ? Math.max(0, Math.min(pageCount - 1, Math.floor(requestedPageIndex)))
    : 0;
  return {
    pageIndex,
    pageCount,
    start: Math.min(count, pageIndex * size),
    end: Math.min(count, (pageIndex + 1) * size),
  };
}

/** Returns the roving-tabindex destination for a mode list, or null for unrelated keys. */
export function getEigenmodeListFocusIndex(
  currentIndex: number,
  itemCount: number,
  key: string,
): number | null {
  if (itemCount <= 0) return null;
  if (key === "Home") return 0;
  if (key === "End") return itemCount - 1;
  if (key !== "ArrowDown" && key !== "ArrowRight" && key !== "ArrowUp" && key !== "ArrowLeft") {
    return null;
  }
  const current = Number.isFinite(currentIndex)
    ? Math.max(0, Math.min(itemCount - 1, Math.floor(currentIndex)))
    : 0;
  const delta = key === "ArrowDown" || key === "ArrowRight" ? 1 : -1;
  return (current + delta + itemCount) % itemCount;
}
