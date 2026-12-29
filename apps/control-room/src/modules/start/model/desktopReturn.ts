/** Coalesce desktop focus and visibility events without dropping the final read. */
export function onDesktopReturn(refresh: () => void, lastRead: () => number) {
  if (typeof window === "undefined") return () => undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const read = () => {
    clearTimeout(timer);
    timer = undefined;
    if (document.visibilityState !== "hidden") refresh();
  };
  const schedule = () => {
    if (document.visibilityState === "hidden") return;
    const remaining = 750 - (Date.now() - lastRead());
    if (remaining <= 0) read();
    else timer ??= setTimeout(read, Math.min(750, remaining));
  };
  window.addEventListener("focus", schedule);
  document.addEventListener("visibilitychange", schedule);
  return () => {
    clearTimeout(timer);
    window.removeEventListener("focus", schedule);
    document.removeEventListener("visibilitychange", schedule);
  };
}
