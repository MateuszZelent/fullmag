/**
 * Monotonic generation counter incremented on every local workspace view
 * transition (Home overlay, preview selection, Analyze session tab, peer
 * instance tab, or tab strip selection). Async operations such as
 * `study.import-state` compare this generation so late responses never
 * overwrite the active session or apply stale UI state after the user leaves
 * (or leaves and returns to) the originating view.
 */
let generation = 0;

export const workspaceViewGeneration = {
  current: (): number => generation,
  bump: (): number => {
    generation += 1;
    return generation;
  },
  resetForTests: (): void => {
    generation = 0;
  },
};
