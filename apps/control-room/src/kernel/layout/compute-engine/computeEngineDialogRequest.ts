type ComputeEngineDialogListener = (message?: string, sweepId?: string) => void;

const listeners = new Set<ComputeEngineDialogListener>();

export function requestComputeEngineDialogOpen(message?: string, sweepId?: string): void {
  for (const listener of [...listeners]) listener(message, sweepId);
}

export function subscribeComputeEngineDialogOpenRequest(
  listener: ComputeEngineDialogListener,
): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
