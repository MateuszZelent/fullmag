import type { AttemptEventRecord } from "@testlab/contracts";

// Match listRecentEvents ordering when a snapshot and the live stream overlap.
export function mergePortalEvents(
  current: readonly AttemptEventRecord[],
  received: readonly AttemptEventRecord[],
): AttemptEventRecord[] {
  const byId = new Map(current.map(event => [event.event_id, event]));
  for (const event of received) byId.set(event.event_id, event);
  return [...byId.values()].sort((a, b) => a.created_at === b.created_at
    ? b.seq - a.seq : a.created_at > b.created_at ? -1 : 1).slice(0, 100);
}
