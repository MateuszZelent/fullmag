import { describe, expect, it, vi } from "vitest";
import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import type { AnalysisContextStore } from "@/kernel/analysis";
import { MagneticTexturesModuleStore } from "./magneticTexturesStore";
import { maxTextureSampleIndex, nearestTextureTimeIndex, resolveTextureSampleIndex } from "./textureTimeCursor";

const TEST_SCOPE = "session=r&epoch=r%401&request_scope_epoch=api%3A1";

describe("texture time cursor", () => {
  it("finds the last sample in large lattices without spreading points onto the call stack", () => {
    const points = Array.from({length:100_000}, (_, sampleIndex) => ({sampleIndex}));
    expect(maxTextureSampleIndex([{points}, {points:[...points, {sampleIndex:120_000}]}])).toBe(120_000);
    expect(maxTextureSampleIndex([])).toBe(0);
    expect(maxTextureSampleIndex([{points:[{sampleIndex:NaN}, {sampleIndex:-1}]}])).toBe(0);
  });
  it("maps probe times to trajectory times rather than reusing probe indices", () => {
    const trajectory = [0, 1e-9, 2e-9, 3e-9];
    const probes = [0.2e-9, 2.8e-9];
    expect(nearestTextureTimeIndex(trajectory, probes[1]!)).toBe(3);
  });
  it("does not turn missing times into a valid cursor", () => {
    expect(nearestTextureTimeIndex([NaN, Infinity], 1)).toBeNull();
    expect(nearestTextureTimeIndex([0, 1], NaN)).toBeNull();
    expect(nearestTextureTimeIndex([NaN, 2, 4], 3)).toBe(1);
  });
  it("resolves sparse frames and advances across gaps in either direction", () => {
    const points = [3, 7, 11].map(sampleIndex => ({sampleIndex}));
    expect(resolveTextureSampleIndex(points, 0)).toBe(3);
    expect(resolveTextureSampleIndex(points, 5)).toBe(3);
    expect(resolveTextureSampleIndex(points, 4, 1)).toBe(7);
    expect(resolveTextureSampleIndex(points, 10, -1)).toBe(7);
    expect(resolveTextureSampleIndex([], 1)).toBeNull();
  });
  it("selects the actual first sample of a later track and keeps the cursor aligned", async () => {
    const samples = [["A",0],["A",1],["B",2],["B",3]].map(([id,t]) => ({
      track_id:String(id),segment_id:String(id)+"-seg",frame_id:"f"+t,detection_id:String(id)+t,
      sequence:Number(t),time_s:Number(t)*1e-9,wrapped_m:[Number(t)*1e-9,0],
      unwrapped_m:[Number(t)*1e-9,0],
    }));
    const api = {getSessionScopeKey:()=>TEST_SCOPE,analysis:{textures:{
      async submitJob() { return {job_id:"job",operation:"track",status:"completed",result_id:"track"}; },
      async result() { return {result_id:"track",revision:"track",source_id:"source",blocks:[],warnings:[],provenance:{},summary:{}}; },
      async tracks() { return {result_id:"track",items:samples,tracks:[],next_cursor:null}; },
      async events() { return {result_id:"track",items:[],next_cursor:null}; },
    }}} as unknown as ControlRoomApi;
    const store = new MagneticTexturesModuleStore();
    store.syncSourceOwner({kind:"saved-run",id:"saved:r",runId:"r",folderPath:"/data/r",label:"R"});
    await store.runAnalysis(api,"track");
    store.selectTrackAndFrame({trackId:"A",frameIndex:0});
    store.toggleTrackSelection("B");
    store.toggleTrackSelection("B");
    expect(store.getSnapshot()).toMatchObject({focusedTrackId:"B",inspectedFrameIndex:2});
    expect(store.getSnapshot().tracks.find(t=>t.trackId === "B")?.points[0]?.timeS).toBe(2e-9);
    store.selectTrackAndFrame({trackId:"A",frameIndex:0});
    store.selectTrackAndFrame({trackId:"B"});
    expect(store.getSnapshot()).toMatchObject({focusedTrackId:"B",inspectedFrameIndex:2});
    store.selectTrackAndFrame({frameIndex:3});
    expect(store.getSnapshot()).toMatchObject({focusedTrackId:"B",inspectedFrameIndex:3});
  });
  it("preserves the measured track and synchronizes the waveguide cursor in both directions", async () => {
    const items = ["A", "B"].flatMap(id => [0, 1e-9, 2e-9, 3e-9].map((time, i) => ({
      track_id:id, segment_id:id + "-seg", frame_id:"f" + i, detection_id:id + i,
      sequence:i, time_s:time, wrapped_m:[i * 1e-9,0], unwrapped_m:[i * 1e-9,0],
    })));
    const api = {getSessionScopeKey:()=>TEST_SCOPE,analysis:{textures:{
      async submitJob(request: {operation:string}) {
        return {job_id:"job",operation:request.operation,status:"completed",result_id:request.operation};
      },
      async result(id: string) {
        return {result_id:id,revision:id,source_id:"source",blocks:[],warnings:[],provenance:{},
          summary:id === "waveguide" ? {selected_track_id:"B",times_s:[0,1e-9,2e-9,3e-9],
            s_m:[0,1e-9,2e-9,3e-9],protocol_provenance:{source_case:"W4"}} : {}};
      },
      async tracks(id: string) { return {result_id:id,items,tracks:[],next_cursor:null}; },
      async events(id: string) { return {result_id:id,items:[],next_cursor:null}; },
    }}} as unknown as ControlRoomApi;
    const store = new MagneticTexturesModuleStore();
    store.syncSourceOwner({kind:"saved-run",id:"saved:r",runId:"r",folderPath:"/data/r",label:"R"});
    await store.runAnalysis(api,"track");
    store.selectTrackAndFrame({trackId:"B",frameIndex:2});
    await store.runAnalysis(api,"waveguide",{track_id:"B"});
    expect(store.getSnapshot()).toMatchObject({focusedTrackId:"B",inspectedFrameIndex:2,waveguideCursorIndex:2});
    const publish = vi.spyOn(store,"publishSpatialContext").mockImplementation(() => undefined);
    const context = {} as AnalysisContextStore;
    store.setWaveguideCursorIndex(3,context);
    expect(store.getSnapshot()).toMatchObject({focusedTrackId:"B",inspectedFrameIndex:3,waveguideCursorIndex:3});
    expect(publish).toHaveBeenCalledWith(context);
    store.selectTrackAndFrame({trackId:"B",frameIndex:1},context);
    expect(store.getSnapshot().waveguideCursorIndex).toBe(1);
    expect(store.getSnapshot().waveguide.resultId).toBe("waveguide");
    for (const t of [5e-9,1.5e-9]) {
      store.setWaveguideMapTime(t,context);
      expect(store.getSnapshot()).toMatchObject({waveguideMapTimeS:t, waveguideCursorIndex:1, inspectedFrameIndex:1});
    }
    store.setWaveguideMapTime(2e-9,context);
    expect(store.getSnapshot()).toMatchObject({waveguideMapTimeS:null, waveguideCursorIndex:2, inspectedFrameIndex:2});
    store.setWaveguideProtocol("W2");
    store.setWaveguideMapTime(1e-9,context);
    expect(store.getSnapshot()).toMatchObject({waveguideMapTimeS:null, waveguideCursorIndex:0, inspectedFrameIndex:2});
    store.syncSourceOwner({kind:"saved-run",id:"saved:s",runId:"s",folderPath:"/data/s",label:"S"});
    expect(store.getSnapshot().waveguide.resultId).toBeNull();
  });
});
