type ComputeEngineDialogListener = () => void;

const listeners = new Set<ComputeEngineDialogListener>();

export function requestComputeEngineDialogOpen(): void {
  for (const listener of [...listeners]) listener();
}

export function subscribeComputeEngineDialogOpenRequest(
  listener: ComputeEngineDialogListener,
): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
