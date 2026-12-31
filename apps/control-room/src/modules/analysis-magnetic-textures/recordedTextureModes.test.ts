import { describe, expect, it } from "vitest";
import type { AnalysisSource } from "@/kernel/analysis";
import type { TextureSupportWireV2 } from "@/kernel/api/apiTypes";
import type { MagneticTextureTrackSeries } from "./magneticTexturesTypes";
import { parseRecordedFrequencies, recordedModeAvailability, recordedModeRequest, usableTrack, validateRecordedClock } from "./recordedTextureModes";

const source: AnalysisSource = {kind:"standalone-file", id:"field", path:"/results/field.zarr", format:"zarr_v2", label:"field"};
const support: TextureSupportWireV2 = {object_id:"film", plane:"xy", origin_m:[0,0,0],
  u_axis:[1,0,0], v_axis:[0,1,0], normal:[0,0,1], slice_offset_m:2e-9, cell_size_m:[2e-9,2e-9]};
const track: MagneticTextureTrackSeries = {trackId:"core", label:"Core", objectId:"film", textureClass:"skyrmion",
  points:Array.from({length:101}, (_, i) => ({sequence:i, sampleIndex:i, frameId:"f"+i, trackId:"core",
    segmentId:"s", timeS:i*1e-12, xM:1e-9, yM:2e-9, unwrappedXM:1e-9, unwrappedYM:2e-9,
    imageShift:[0,0] as const, vxMS:null, vyMS:null, qLocal:-1, polarity:-1, circulation:null,
    helicityRad:null, radiusM:null, semiAxesM:null, orientationRad:null, circularity:null,
    wallWidthM:null, energyJ:null, qualityCode:"ok"}))};
const input = {source, support, discretization:"fdm" as const, tracks:[track],
  baseTrackParameters:{config:{texture_family:"skyrmion"},support:{roi_bounds_m:{u_min_m:0,u_max_m:1,v_min_m:0,v_max_m:1}}}};

describe("recorded texture mode requests", () => {
  it("uses the selected track and reference frame, SI frequencies and original tracking settings", () => {
    expect(recordedModeAvailability(input)).toBeNull();
    expect(recordedModeRequest(input, "core", "f7", "50, 80")).toEqual({
      config:{texture_family:"skyrmion"}, object_id:"film", track_id:"core", frame_id:"f7",
      support:{roi_bounds_m:input.baseTrackParameters.support.roi_bounds_m, plane:"xy",
        slice_mode:"coordinate", slice_coordinate_m:2e-9, flip_normal:false},
      recorded_modes:{frequencies_hz:[50e9,80e9],equilibrium_frame_index:7}});
  });
  it("rejects absent histories, unsupported geometry and track gaps", () => {
    expect(recordedModeAvailability({...input,discretization:"fem"})).toBeTruthy();
    expect(recordedModeAvailability({...input,source:{kind:"active-study",id:"s",sessionId:"s",
      runId:"current",status:"running",label:"live"}})).toBeTruthy();
    expect(recordedModeAvailability({...input,support:{...support,normal:[0,0,-1]}})).toBeTruthy();
    expect(recordedModeAvailability({...input,baseTrackParameters:null})).toBeTruthy();
    expect(usableTrack({...track,points:track.points.slice(1)}, "film")).toBe(false);
    expect(() => recordedModeRequest(input,"core","missing","50")).toThrow();
  });
  it("rejects invalid units, duplicate frequencies, insufficient duration and undersampling", () => {
    expect(parseRecordedFrequencies("1e1 20")).toEqual([10e9,20e9]);
    for (const raw of ["", "0", "-1", "NaN", "1, 1", "1 GHz", "1 2 3 4 5 6 7 8 9"])
      expect(() => parseRecordedFrequencies(raw)).toThrow();
    expect(() => validateRecordedClock(track,[1e9])).toThrow(/four periods/);
    expect(() => validateRecordedClock(track,[300e9])).toThrow(/five samples/);
    expect(() => validateRecordedClock(track,[50e9,60e9])).toThrow(/separation/);
    expect(() => validateRecordedClock({...track,points:track.points.map((p,i)=>i===4 ? {...p,timeS:4.5e-12} : p)},[50e9]))
      .toThrow(/uniformly/);
  });
});
