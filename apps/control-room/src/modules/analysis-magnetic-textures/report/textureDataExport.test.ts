import { describe, expect, it, vi } from "vitest";

import type { TextureEventWireV2 } from "@/kernel/api/apiTypes";

import { buildMagneticTexturesPythonScript, exportTexturesDatasetToJson, exportTracksToCsv } from "../magneticTexturesModel";
import type { MagneticTextureTrackPoint, MagneticTextureTrackSeries } from "../magneticTexturesTypes";
import { buildTextureVectorPlot, rasterizeTexturePlot, selectTextureExportData } from "./textureDataExport";

function point(patch: Partial<MagneticTextureTrackPoint> = {}): MagneticTextureTrackPoint {
  return {sampleIndex:0,frameId:"frame",trackId:"A",segmentId:"s1",timeS:2e-12,
    xM:1e-9,yM:2e-9,unwrappedXM:3e-9,unwrappedYM:4e-9,imageShift:[0,0],
    vxMS:3,vyMS:4,qLocal:1,polarity:null,circulation:null,helicityRad:null,radiusM:5e-9,
    semiAxesM:null,orientationRad:null,circularity:null,wallWidthM:null,energyJ:null,qualityCode:"ok",...patch};
}
const track = (id: string, points: readonly MagneticTextureTrackPoint[] = [point()]): MagneticTextureTrackSeries =>
  ({trackId:id,label:id,objectId:"obj",textureClass:"skyrmion",points});
const event: TextureEventWireV2 = {event_id:"e",kind:"birth",status:"confirmed",
  t_begin_s:0,t_end_s:1,before_ids:["A"],after_ids:["B"],reason_codes:[]};

describe("scientific texture export", () => {
  it("selects tracks and preserves cross-track event provenance", () => {
    const data = selectTextureExportData([track("A"),track("B")],[event],["A"]);
    expect(data.tracks.map(t=>t.trackId)).toEqual(["A"]);
    expect(data.events).toEqual([event]);
    expect(selectTextureExportData(data.tracks,data.events,[])).toEqual({tracks:[],events:[]});
  });

  it("exports SI data with CSV escaping and explicit JSON selection", () => {
    const csv = exportTracksToCsv([track('A,"B"', [point({qualityCode:"ok, measured"})])]);
    expect(csv.split("\n")[0]).toContain("time_s,x_m,y_m");
    expect(csv).toContain('"A,""B"""');
    expect(csv).toContain('"ok, measured"');
    expect(csv).toContain("2e-12,1e-9,2e-9,3e-9,4e-9,3,4,1");
    const json = JSON.parse(exportTexturesDatasetToJson({sourceLabel:"source",resultId:"r",
      selectedTrackIds:["A"],invariants:{} as never,tracks:[track("A")],events:[event],provenance:{} as never}));
    expect(json).toMatchObject({result_id:"r",selected_track_ids:["A"],invariants_scope:"source_result"});
  });

  it("renders measured plots in readable units and never bridges missing samples or segments", () => {
    const points = [point(),point({timeS:3e-12,qLocal:null}),
      point({timeS:4e-12,qLocal:0.5}),point({timeS:5e-12,segmentId:"s2",qLocal:0.4})];
    const plot = buildTextureVectorPlot([track("<script>&",points)],"charge","publication_light");
    expect(plot.omittedPoints).toBe(1);
    expect(plot.svg).toContain("Time (ps)");
    expect(plot.svg).toContain("Q (1)");
    expect(plot.svg).toContain("&lt;script&gt;&amp;");
    expect(plot.svg).not.toContain("<script>");
    expect((plot.svg?.match(/<circle /g) ?? [])).toHaveLength(3);
    expect(buildTextureVectorPlot([track("A",[point({vxMS:null})])],"speed","presentation_dark").svg).toBeNull();
    expect(buildTextureVectorPlot([track("A")],"speed","presentation_dark").svg).toContain("Speed (m/s)");
  });

  it("refuses oversized plots without silently decimating data", () => {
    const plot = buildTextureVectorPlot([track("A",Array.from({length:20_001},()=>point()))],"trajectory","publication_light");
    expect(plot.svg).toBeNull();
    expect(plot.reason).toContain("20,000");
  });

  it("generates an editable source-bound Python workflow with selection validation", () => {
    const script = buildMagneticTexturesPythonScript({sourceLabel:"test",classifier:{
      phasorConvention:"exp_plus_i_omega_t",
    } as never,reportTheme:"publication_light",outputPptxFilename:"report.pptx",
      analysis:{operation:"track",parameters:{},source:{kind:"artifact_path",path:"/data/input.zarr"},objectId:null,support:null},
      selectedTrackIds:["A"]});
    expect(script).toContain("/data/input.zarr");
    expect(script).toContain("Selected track IDs are absent");
    expect(script).toContain("result['samples'] =");
    expect(script).toContain("summary_scope");
  });

  it("revokes the SVG URL when PNG decoding fails", async () => {
    const create = vi.fn(() => "blob:test"), revoke = vi.fn();
    vi.stubGlobal("URL",{createObjectURL:create,revokeObjectURL:revoke});
    vi.stubGlobal("Image",class {
      onerror: (() => void) | null = null;
      set src(_value: string) { this.onerror?.(); }
    });
    try {
      await expect(rasterizeTexturePlot("<svg/>")).rejects.toThrow("decoded");
      expect(revoke).toHaveBeenCalledWith("blob:test");
    } finally { vi.unstubAllGlobals(); }
  });
});
