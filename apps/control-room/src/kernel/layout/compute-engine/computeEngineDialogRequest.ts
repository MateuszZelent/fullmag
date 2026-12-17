type ComputeEngineDialogListener = (message?: string) => void;

const listeners = new Set<ComputeEngineDialogListener>();

export function requestComputeEngineDialogOpen(message?: string): void {
  for (const listener of [...listeners]) listener(message);
}

export function subscribeComputeEngineDialogOpenRequest(
  listener: ComputeEngineDialogListener,
): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
