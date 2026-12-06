/**
 * Monotonic generation counter incremented on every explicit user local
 * workspace view transition (Home overlay open/close, preview selection,
 * Analyze session tab, peer instance tab, or tab strip selection).
 * Programmatic/automatic shell reconciliation (such as `WorkspaceShellClient`
 * auto-closing Home when a newly imported session activates) intentionally
 * does NOT bump this counter so an import initiated from Home can still apply
 * its restored `ui_state`.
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
