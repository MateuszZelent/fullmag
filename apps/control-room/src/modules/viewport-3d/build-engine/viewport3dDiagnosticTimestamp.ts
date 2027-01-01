/** The recorder groups events by Unix time. Keep job timings on the scheduler clock. */
export function viewport3DDiagnosticTimestamp(completedAtMs: number): number {
  const clock = globalThis.performance;
  if (!clock?.now) return completedAtMs; // The schedulers used Date.now().
  if (!Number.isFinite(clock.timeOrigin)) return Date.now();
  return Math.round(clock.timeOrigin + completedAtMs);
}
