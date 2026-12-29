// @vitest-environment jsdom
import { act, createElement, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { analysisContextStore } from "@/kernel/analysis";
import { ANALYZE_MODULE_REGISTRY } from "@/kernel/analysis/analyzeModuleRegistry";
import { normalizeLiveTextureFrameWire, normalizeTextureResultManifestWire, normalizePptxExportRequestWire, type ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import { exportTexturesDatasetToJson, exportTracksToCsv, magneticTexturesPlugin, magneticTexturesStore,
  MagneticTexturesModuleStore, buildMagneticTexturesPythonScript } from "./public";
import { sha256HexSync } from "./components/ReportDomainView";
import fege from "./fig3_5.skyrmion.json";
import { recoverLiveTextureFrames } from "./liveTextureFrameRecovery";
import { gyrotropicCandidateFrequencyHz, isGyrotropicCandidate, textureBatchMembers } from "./textureBatchAnalysis";
import * as trajectoryClient from "@/shared/domain/analysis/trajectoryPostprocessingApi";

let root: Root | null = null;
let container: HTMLDivElement | null = null;
beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  magneticTexturesStore.resetToDefault();
  analysisContextStore.reset();
});
afterEach(() => {
  if (root) act(() => root?.unmount());
  container?.remove();
  root = null;
  container = null;
});
function mount(element: ReactElement): HTMLDivElement {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => root?.render(element));
  return container;
}
function sample(track: string, time: number, x: number, sequence: number) {
  return {track_id:track, segment_id:track + "-seg", frame_id:"frame-" + sequence,
    detection_id:"det-" + sequence, sequence, time_s:time, wrapped_m:[x, 0],
    unwrapped_m:[x, 0], velocity_m_s:null, quality_code:"ok"};
}
function mockApi() {
  const tracks = vi.fn(async (_id: string, query: {cursor?: string}) => ({
    result_id:"res-1", revision:"1", tracks:[{track_id:"A",object_id:"obj",dominant_class:"skyrmion"}],
    items:query.cursor ? [sample("A", 2, 4e-9, 1)] : [sample("A", 1, 3e-9, 0)],
    next_cursor:query.cursor ? null : "1",
  }));
  const submitJob = vi.fn(async () => ({job_id:"job-1",operation:"track",status:"completed",result_id:"res-1"}));
  const result = vi.fn(async () => ({result_id:"res-1", provenance:{requested_execution:"auto",resolved_execution:"cpu",
    discretization:"fdm",analysis_device:"cpu"}, warnings:[], completeness:{is_complete:true},
    summary:{operation:"track"}}));
  const events = vi.fn(async () => ({result_id:"res-1",revision:"1",items:[],next_cursor:null}));
  const exportPptx = vi.fn(async () => ({output_path:"/reports/test.pptx",sha256:"a".repeat(64),slide_count:2}));
  const api = {analysis:{textures:{submitJob,result,tracks,events},reports:{exportPptx}}} as unknown as ControlRoomApi;
  return {api,submitJob,tracks,events,exportPptx};
}
describe("Magnetic Textures", () => {
  it("registers the core plugin and starts without invented measurements", async () => {
    const plugin = await ANALYZE_MODULE_REGISTRY.loadPlugin("analysis.magnetic-textures");
    expect(plugin.RightToolPanels).toHaveLength(4);
    expect(plugin.commands).toHaveLength(6);
    const dom = mount(createElement(magneticTexturesPlugin.LeftPanel, {moduleId:"analysis.magnetic-textures"}));
    expect(magneticTexturesStore.getSnapshot().tracks).toHaveLength(0);
    expect(magneticTexturesStore.getSnapshot().invariants.trust).toBe("unavailable");
    const button = dom.querySelector<HTMLButtonElement>("[data-testid='magtex-load-fege-sample']");
    expect(button).not.toBeNull();
    act(() => button?.click());
    const state = magneticTexturesStore.getSnapshot();
    expect(state.tracks[0]?.points).toHaveLength(fege.samples.length);
    expect(state.tracks[0]?.points[0]?.xM).toBe(fege.samples[0]?.x_m);
    expect(state.tracks[0]?.points[50]?.xM).toBe(fege.samples[50]?.x_m);
    expect(state.tracks[0]?.points[0]?.vxMS).toBeNull();
    expect(state.tracks[0]?.points[0]?.radiusM).toBeNull();
    expect(state.hasSavedFieldFrames).toBe(false);
    expect(state.invariants.trust).toBe("diagnostic");
    expect(exportTracksToCsv(state.tracks).split("\n")[0]).toContain("time_s,x_m,y_m");
    expect(JSON.parse(exportTexturesDatasetToJson({sourceLabel:state.sourceDatasetLabel,
      invariants:state.invariants,tracks:state.tracks,events:state.events,provenance:state.provenance})).schema)
      .toBe("fullmag.magnetic_textures.v1");
  });
  it("loads every measured page, retains identity and exports only the actual result", async () => {
    const store = new MagneticTexturesModuleStore();
    const m = mockApi();
    store.syncSourceOwner({kind:"saved-run",id:"saved:a",runId:"a",label:"A"});
    await store.runAnalysis(m.api, "track", {object_id:"obj"});
    expect(m.submitJob).toHaveBeenCalledWith(expect.objectContaining({
      source:expect.objectContaining({kind:"saved_run",run_id:"a"}),object_id:"obj",operation:"track"}));
    expect(m.tracks).toHaveBeenCalledTimes(2);
    expect(store.getSnapshot().tracks[0]?.points.map(p=>p.xM)).toEqual([3e-9,4e-9]);
    expect(store.getSnapshot().tracks[0]?.objectId).toBe("obj");
    await store.exportPptxReport(m.api);
    expect(m.exportPptx).toHaveBeenCalledWith(expect.objectContaining({result_id:"res-1"}));
  });
  it("rejects exports without a measured result and clears results on source changes", async () => {
    const store = new MagneticTexturesModuleStore();
    const m = mockApi();
    await expect(store.exportPptxReport(m.api)).rejects.toThrow("Run a source-bound analysis");
    expect(m.exportPptx).not.toHaveBeenCalled();
    store.syncSourceOwner({kind:"saved-run",id:"saved:a",runId:"a",label:"A"});
    await store.runAnalysis(m.api,"track");
    store.syncSourceOwner({kind:"standalone-file",id:"file:b",path:"/data/b.zarr",format:"zarr_v2",label:"B"});
    expect(store.getSnapshot().tracks).toHaveLength(0);
    await expect(store.exportPptxReport(m.api)).rejects.toThrow("Run a source-bound analysis");
  });
  it("emits executable Python with the measured request and no guessed field data", () => {
    const store = new MagneticTexturesModuleStore();
    const script = buildMagneticTexturesPythonScript({sourceLabel:"test",classifier:store.getSnapshot().classifierConfig,
      reportTheme:"publication_light",outputPptxFilename:"test.pptx",
      analysis:{operation:"waveguide",parameters:{waveguide:{kind:"straight",width_m:1e-8}},
        source:{kind:"artifact_path",path:"/data/a.zarr"},objectId:"obj",support:null}});
    expect(script).toContain("execute_texture_analysis_job(request)");
    expect(script).toContain("export_texture_report");
    expect(script).toContain("/data/a.zarr");
    expect(script).toContain("waveguide");
    expect(script).not.toContain("# mode_result =");
  });
  it("keeps unavailable Thiele values null and preserves the actual fit regime", () => {
    const manifest = normalizeTextureResultManifestWire({result_id:"r",blocks:[],warnings:[],
      thiele_fit:{schema_version:"thiele_fit.v1",fit_regime:"not_identifiable",
        dissipation_tensor_2x2:null,spring_tensor_2x2:null,r_squared:null,provenance:{}}});
    expect(manifest.thiele_fit).toMatchObject({fit_regime:"not_identifiable",
      dissipation_tensor_2x2:null,spring_tensor_2x2:null,r_squared:null});
  });
  it("renders measured circular dichroism from the result summary", async () => {
    const store = new MagneticTexturesModuleStore();
    const m = mockApi();
    const manifest = normalizeTextureResultManifestWire({result_id:"res-1",blocks:[],warnings:[],
      summary:{circular_dichroism:{frequencies_hz:[1e9,2e9],chi_plus_imag_loss:[1,null],
        chi_minus_imag_loss:[2,3],d_cd:[1/3,null]}},provenance:{}});
    const api = {...m.api,analysis:{...m.api.analysis,textures:{...m.api.analysis.textures,
      result:async()=>manifest}}} as unknown as ControlRoomApi;
    store.syncSourceOwner({kind:"saved-run",id:"saved:a",runId:"a",label:"A"});
    await store.runAnalysis(api,"classify_modes");
    const spec = store.getSnapshot().spectroscopy;
    expect(spec.frequenciesHz).toEqual([1e9,2e9]);
    expect(spec.chiPlusImag[0]).toBe(1);
    expect(Number.isNaN(spec.chiPlusImag[1])).toBe(true);
    expect(Number.isNaN(spec.circularDichroism[1])).toBe(true);
  });
  it("does not claim a saved vector frame from live field availability alone", async () => {
    const store = new MagneticTexturesModuleStore();
    const m = mockApi();
    const api = {...m.api,analysis:{...m.api.analysis,textures:{...m.api.analysis.textures,
      createSubscription:async()=>({subscription_id:"sub",monitor_id:"mon"}),
      deleteSubscription:async()=>({deleted:true})}}} as unknown as ControlRoomApi;
    store.syncSourceOwner({kind:"active-study",id:"live:a",sessionId:"a",runId:"current",label:"A",status:"partial"});
    await store.startLive(api,"obj","mon");
    const frame = normalizeLiveTextureFrameWire({monitor_id:"mon",frame_id:"mon-f000000",sequence:0,
      source_time_s:1,field_available:true,track_samples:[sample("A",1,3e-9,0)],detections:[],events:[]});
    expect(frame.field_available).toBe(true);
    store.acceptLiveFrame(frame);
    expect(store.getSnapshot().tracks).toHaveLength(1);
    expect(store.getSnapshot().hasSavedFieldFrames).toBe(false);
    await store.stopLive(api);
  });
  it("recovers live frames in order with bounded concurrent requests", async () => {
    const applied: number[] = [];
    let active = 0, peak = 0;
    await recoverLiveTextureFrames({first:0,last:19,signal:new AbortController().signal,
      fetchFrame:async sequence=>{
        active += 1;
        peak = Math.max(peak,active);
        if (sequence === 0) await new Promise(resolve=>setTimeout(resolve, 5));
        else await Promise.resolve();
        active -= 1;
        return sequence;
      },applyFrame:frame=>applied.push(frame)});
    expect(applied).toEqual(Array.from({length:20},(_,i)=>i));
    expect(peak).toBeGreaterThan(1);
    expect(peak).toBeLessThanOrEqual(8);
  });
  it("does not fetch frames after recovery is aborted", async () => {
    const controller = new AbortController();
    controller.abort();
    const fetchFrame = vi.fn(async (sequence:number)=>sequence);
    const applyFrame = vi.fn();
    await recoverLiveTextureFrames({first:0,last:9,signal:controller.signal,fetchFrame,applyFrame});
    expect(fetchFrame).not.toHaveBeenCalled();
    expect(applyFrame).not.toHaveBeenCalled();
  });
  it("compares only explicit manifest parameters and retains successful batch results after a failure", async () => {
    const source = {kind:"folder-batch" as const,id:"batch",rootPath:"/sweep",label:"Sweep",
      memberPaths:["/sweep/a.zarr","/sweep/b.zarr","/sweep/c.zarr"],discoveryRevision:1};
    const scan = {root_path:"/sweep",members:source.memberPaths.map((path,i)=>({
      path,name:path.split("/").at(-1)!,kind:"trajectory" as const,size_bytes:0,sweep_value:i+1})),
      detected_sweep:{name:"H",unit:"mT",source:"manifest",values:[1,2,3]},warnings:[]};
    expect(textureBatchMembers(source,scan).map(m=>m.parameterValue)).toEqual([1,2,3]);
    expect(textureBatchMembers(source,{...scan,detected_sweep:{...scan.detected_sweep,source:"filename"}})
      .every(m=>m.parameterValue === null)).toBe(true);
    const spy = vi.spyOn(trajectoryClient,"createTrajectoryPostprocessingClient").mockReturnValue(
      {scanTrajectoryFolder:async()=>scan} as unknown as ReturnType<typeof trajectoryClient.createTrajectoryPostprocessingClient>);
    try {
      const m = mockApi();
      const exportPptx = vi.fn(async()=>({output_path:"/r.pptx",sha256:"a".repeat(64),slide_count:2}));
      const submitJob = vi.fn(async (request:{source:{path:string}})=>{
        if (request.source.path.includes("b.zarr")) throw new Error("unreadable member");
        return {job_id:request.source.path,status:"completed",result_id:request.source.path};
      });
      const api = {...m.api,analysis:{...m.api.analysis,textures:{...m.api.analysis.textures,submitJob,
        result:async(id:string)=>normalizeTextureResultManifestWire({result_id:id,blocks:[],warnings:[],
          completeness:{is_complete:true},summary:{},provenance:{}}),
        tracks:async(id:string)=>({result_id:id,items:[sample("A",1,3e-9,0)],tracks:[],next_cursor:null}),
        events:async(id:string)=>({result_id:id,items:[],next_cursor:null})},reports:{exportPptx}}} as unknown as ControlRoomApi;
      const store = new MagneticTexturesModuleStore();
      store.syncSourceOwner(source);
      await store.runAnalysis(api,"track");
      expect(store.getSnapshot().sweepRows.map(r=>r.status)).toEqual(["ok","failed","ok"]);
      expect(store.getSnapshot().sweepRows[1]?.error).toBe("unreadable member");
      await store.exportPptxReport(api);
      expect(exportPptx).toHaveBeenCalledWith(expect.objectContaining({
        result_id:"/sweep/a.zarr",comparison_result_ids:["/sweep/c.zarr"]}));
    } finally { spy.mockRestore(); }
  });
  it("keeps arbitrary, ambiguous and unqualified modes out of the gyrotropic candidate frequency", () => {
    const candidate = {modeId:"g",frequencyHz:2e9,nR:0,m:1,nZ:null,rotarySense:"cw" as const,
      classificationStatus:"classified" as const,coreLocalizationEta:0.7};
    const modes = (items: typeof candidate[]) => items as unknown as Parameters<typeof gyrotropicCandidateFrequencyHz>[0];
    expect(isGyrotropicCandidate(candidate)).toBe(true);
    expect(isGyrotropicCandidate({...candidate,nR:1})).toBe(false);
    expect(isGyrotropicCandidate({...candidate,m:2})).toBe(false);
    expect(isGyrotropicCandidate({...candidate,nZ:1})).toBe(false);
    expect(isGyrotropicCandidate({...candidate,coreLocalizationEta:0})).toBe(false);
    expect(gyrotropicCandidateFrequencyHz(modes([candidate]),"diagnostic")).toBeNull();
    expect(gyrotropicCandidateFrequencyHz(modes([candidate]),"qualified")).toBe(2e9);
    expect(gyrotropicCandidateFrequencyHz(modes([candidate,{...candidate,modeId:"g2",m:-1}]),"qualified")).toBeNull();
  });
  it("forwards comparison result IDs in the report request", () => {
    const wire = normalizePptxExportRequestWire({result_id:"a",comparison_result_ids:["b"],
      output_filename:"r.pptx",theme:"publication_light",overwrite:false,include_sections:[]});
    expect(wire).toMatchObject({result_id:"a",comparison_result_ids:["b"]});
    expect(wire).not.toHaveProperty("compare_run_ids");
  });
  it("checks SHA-256 fallback against a standard vector", () => {
    expect(sha256HexSync(new TextEncoder().encode("abc")))
      .toBe("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
  });
});
