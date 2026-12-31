import { describe, expect, it, vi } from "vitest";
import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";

import { loadTextureExportResult } from "./loadTextureExportResult";

function fakeApi(options: {wrongPage?: boolean; repeatedCursor?: boolean} = {}) {
  const calls: unknown[] = [];
  const sample = (id: string, time: number) => ({
    track_id:id,segment_id:id+"-seg",frame_id:"f"+time,time_s:time,
    wrapped_m:[time,0],unwrapped_m:[time,0],
  });
  const result = vi.fn(async () => ({result_id:"old",revision:"r1",source_id:"source"}));
  const tracks = vi.fn(async (_id: string, query: {cursor?:string}, request: unknown) => {
    calls.push(request);
    return {result_id:options.wrongPage ? "other" : "old",revision:"r1",
      tracks:[{track_id:"A",object_id:"obj",dominant_class:"Vortex"}],
      items:[sample("A",query.cursor ? 1 : 0)],next_cursor:options.repeatedCursor || !query.cursor ? "1" : null};
  });
  const events = vi.fn(async () => ({result_id:"old",revision:"r1",items:[],next_cursor:null}));
  const api = {getSessionScopeKey:()=>"scope",analysis:{textures:{result,tracks,events}}} as unknown as ControlRoomApi;
  return {api,calls,result,tracks,events};
}

describe("selected result export", () => {
  it("reads every page of the selected result under the same scope without running a job", async () => {
    const {api,calls,result,tracks,events} = fakeApi();
    const signal = new AbortController().signal;
    const data = await loadTextureExportResult(api,"old",signal);
    expect(data.tracks[0]?.points).toHaveLength(2);
    expect(data.tracks[0]?.objectId).toBe("obj");
    expect(result).toHaveBeenCalledWith("old",{signal,sessionScopeKey:"scope"});
    expect(tracks).toHaveBeenCalledTimes(2);
    expect(tracks.mock.calls[1]?.[1]).toMatchObject({cursor:"1"});
    expect(calls).toEqual([{signal,sessionScopeKey:"scope"},{signal,sessionScopeKey:"scope"}]);
    expect(events).toHaveBeenCalledWith("old",{limit:1000},{signal,sessionScopeKey:"scope"});
  });
  it("rejects foreign pages and nonadvancing cursors", async () => {
    const signal = new AbortController().signal;
    await expect(loadTextureExportResult(fakeApi({wrongPage:true}).api,"old",signal)).rejects.toThrow("identity");
    await expect(loadTextureExportResult(fakeApi({repeatedCursor:true}).api,"old",signal)).rejects.toThrow("pagination");
  });
  it("does not fetch pages after cancellation", async () => {
    const controller = new AbortController();
    controller.abort();
    const {api,tracks} = fakeApi();
    await expect(loadTextureExportResult(api,"old",controller.signal)).rejects.toThrow("cancelled");
    expect(tracks).not.toHaveBeenCalled();
  });
});
