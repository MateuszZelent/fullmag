import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import type { TextureEventWireV2, TextureTrackSampleWireV2, TextureResultManifestResourceV2,
  TextureTrackPageResourceV2 } from "@/kernel/api/apiTypes";

import { textureWireToTracks } from "../magneticTexturesData";

/** Read an existing result without changing the active analysis or running a job. */
export async function loadTextureExportResult(api: ControlRoomApi, resultId: string, signal: AbortSignal) {
  const options = {signal, sessionScopeKey:api.getSessionScopeKey() ?? undefined};
  const manifest: TextureResultManifestResourceV2 = await api.analysis.textures.result(resultId, options);
  if (manifest.result_id !== resultId) throw new Error("Result identity changed.");
  const samples: TextureTrackSampleWireV2[] = [];
  const events: TextureEventWireV2[] = [];
  let metadata: NonNullable<TextureTrackPageResourceV2["tracks"]> = [];
  for (const kind of ["tracks", "events"] as const) {
    let cursor: string | undefined;
    const seen = new Set<string>();
    do {
      if (signal.aborted) throw new Error("Export loading cancelled.");
      const page = await api.analysis.textures[kind](resultId, {limit:1000, ...(cursor ? {cursor} : {})}, options);
      // The public page response may omit revision; the client then uses result_id.
      if (page.result_id !== resultId || (page.revision !== resultId && page.revision !== manifest.revision))
        throw new Error("Result page identity changed.");
      if (kind === "tracks") {
        const trackPage = page as TextureTrackPageResourceV2;
        metadata = trackPage.tracks ?? metadata;
        samples.push(...trackPage.items);
      } else {
        events.push(...page.items as readonly TextureEventWireV2[]);
      }
      cursor = page.next_cursor ?? undefined;
      if (cursor && seen.has(cursor)) throw new Error("Result pagination did not advance.");
      if (cursor) seen.add(cursor);
    } while (cursor);
  }
  return {manifest, tracks:textureWireToTracks(samples, metadata), events};
}
