type StageRecoveryDialogOpenListener = () => void;
export interface StageRecoverySettingsRequest {
  readonly failureId: string;
  readonly onClosed: () => void;
}
type StageRecoverySettingsListener = (request: StageRecoverySettingsRequest) => void;

const listeners = new Set<StageRecoveryDialogOpenListener>();
const settingsListeners = new Set<StageRecoverySettingsListener>();

/** Ask the mounted live-session recovery host to reopen its current failure. */
export function requestStageRecoveryDialogOpen(): void {
  for (const listener of [...listeners]) listener();
}

export function subscribeStageRecoveryDialogOpenRequest(
  listener: StageRecoveryDialogOpenListener,
): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/**
 * Hand the recovery dialog's settings choice to a mounted settings surface.
 * The callback reopens this exact failure after that surface closes.
 */
export function requestStageRecoverySettingsDialog(
  request: StageRecoverySettingsRequest,
): boolean {
  if (settingsListeners.size === 0) return false;
  for (const listener of [...settingsListeners]) listener(request);
  return true;
}

export function subscribeStageRecoverySettingsRequest(
  listener: StageRecoverySettingsListener,
): () => void {
  settingsListeners.add(listener);
  return () => settingsListeners.delete(listener);
}
