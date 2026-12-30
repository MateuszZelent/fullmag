/** The command journal has its own counter, independent of solver and stage revisions. */
export function commandQueueNeedsRefresh(
  queueRevision: number | null | undefined,
  commandsRevision: number | undefined,
): boolean {
  return commandsRevision !== undefined &&
    commandsRevision > 0 &&
    (queueRevision == null || queueRevision < commandsRevision);
}

const ACTIVE_RUNTIME_COMMAND_STATUSES = new Set([
  "accepted",
  "dispatched",
  "pending",
  "queued",
  "running",
]);

export function isActiveRuntimeCommandStatus(status: string): boolean {
  return ACTIVE_RUNTIME_COMMAND_STATUSES.has(status);
}
