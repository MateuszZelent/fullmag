import type { ObservationFrameListResource, ObservationFrameResource } from "@/kernel/api/apiTypes";
import { mergeObservationFramePages } from "@/kernel/resources/observationFramePagination";

// On reload the status identifies the run before /runs/current returns its
// payload. Missing status and a confirmed session without a run are distinct.
export function explorerRunSource(
  selected: string | null,
  loaded: string | null,
  advertised: string | null | undefined,
): "pending" | "current" | "historical" {
  if (!selected) return "current";
  if (advertised === undefined && !loaded) return "pending";
  return selected === (advertised === undefined ? loaded : advertised) ? "current" : "historical";
}

/** Only look up a frame below its own run and through the scoped frame resource. */
export function explorerFrameId(nodeId: string | null, runId: string | null): string | null {
  if (!nodeId || !runId) return null;
  const prefix = "results:run:" + encodeURIComponent(runId) + ":dynamics:observation-frames:";
  if (!nodeId.startsWith(prefix)) return null;
  try {
    const encoded = nodeId.slice(prefix.length);
    const frameId = decodeURIComponent(encoded);
    return frameId && frameId !== "." && frameId !== ".." && !/[\\/?#]|[\p{Cc}]/u.test(frameId) &&
      encodeURIComponent(frameId) === encoded ? frameId : null;
  } catch {
    return null;
  }
}

export function withSelectedExplorerFrame(
  page: ObservationFrameListResource | null,
  frameId: string | null,
  frame: ObservationFrameResource | null,
): ObservationFrameListResource | null {
  if (!page?.next_cursor || !frame || frame.frame_id !== frameId ||
      frame.run_id !== page.run_id || frame.accepted_state_ref.id.run_id !== page.run_id) return page;
  return mergeObservationFramePages([page], frame);
}
