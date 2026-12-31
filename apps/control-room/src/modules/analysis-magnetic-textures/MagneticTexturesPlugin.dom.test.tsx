// @vitest-environment jsdom
import { act, createElement, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { analysisContextStore } from "@/kernel/analysis";
import { ANALYZE_MODULE_REGISTRY, CORE_ANALYZE_MODULE_MANIFESTS } from "@/kernel/analysis/analyzeModuleRegistry";
import { normalizeLiveTextureFrameWire, normalizeTextureResultManifestWire, normalizePptxExportRequestWire, type ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import { exportTexturesDatasetToJson, exportTracksToCsv, magneticTexturesPlugin, magneticTexturesStore,
  MagneticTexturesModuleStore, buildMagneticTexturesPythonScript } from "./public";
import { sha256HexSync } from "./components/ReportDomainView";
import fege from "./fig3_5.skyrmion.json";
import { recoverLiveTextureFrames } from "./liveTextureFrameRecovery";
import { threeMagnonChannelLabel } from "./magneticTexturesData";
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
  const submitJob = vi.fn(async (request: {operation:string}) => ({job_id:"job-1",operation:request.operation,status:"completed",result_id:"res-1"}));
  const result = vi.fn(async () => ({result_id:"res-1", cache_key:"key-a", dataset_revision:"dataset-3", provenance:{requested_execution:"auto",resolved_execution:"cpu",
    discretization:"fdm",analysis_device:"cpu"}, warnings:[], completeness:{is_complete:true},
    summary:{operation:"track"}}));
  const events = vi.fn(async () => ({result_id:"res-1",revision:"1",items:[],next_cursor:null}));
  const exportPptx = vi.fn(async () => ({
    output_path:"/reports/test.pptx", sha256:"a".repeat(64), slide_count:2,
    provenance_binding:{result_id:"res-1",result_cache_key:"key-a",dataset_revision:"dataset-3"},
  }));
  const api = {getSessionScopeKey:()=>"test-scope",analysis:{textures:{submitJob,result,tracks,events},reports:{exportPptx}}} as unknown as ControlRoomApi;
  return {api,submitJob,tracks,events,exportPptx};
}
describe("Magnetic Textures", () => {
  it("rejects a receipt bound to an older measured dataset", async () => {
    const store = new MagneticTexturesModuleStore();
    const m = mockApi();
    store.syncSourceOwner({kind:"standalone-file",id:"file:a",path:"/a.zarr",format:"zarr_v2",label:"recorded"});
    await store.runAnalysis(m.api, "track");
    m.exportPptx.mockResolvedValueOnce({
      output_path:"/reports/old.pptx",sha256:"b".repeat(64),slide_count:2,
      provenance_binding:{result_id:"res-1",result_cache_key:"key-a",dataset_revision:"dataset-2"},
    });
    await expect(store.exportPptxReport(m.api, undefined, undefined, "test-scope")).rejects.toThrow("receipt");
    expect(store.getSnapshot().reportConfig.lastReceipt).toBeNull();
  });
  it("pins report export and download to the measured session across a session change", async () => {
    const store = new MagneticTexturesModuleStore();
    const m = mockApi();
    const scopeA = "session=a&epoch=a%401&request_scope_epoch=api%3A1";
    const scopeB = "session=b&epoch=b%402&request_scope_epoch=api%3A2";
    const source = (id: string, scope: string) => ({kind:"active-study" as const,
      id:`active-study:${id}:scope=${encodeURIComponent(scope)}:current`, sessionId:id,
      runId:"current",label:id,status:"partial" as const});
    store.syncSourceOwner(source("a", scopeA));
    await store.runAnalysis(m.api, "track");
    expect(m.submitJob).toHaveBeenCalledWith(expect.objectContaining({operation:"track"}), {sessionScopeKey:scopeA});
    expect(m.tracks).toHaveBeenCalledWith("res-1", expect.any(Object), {sessionScopeKey:scopeA});
    await store.exportPptxReport(m.api, undefined, undefined, scopeA);
    expect(m.exportPptx).toHaveBeenCalledWith(expect.objectContaining({
      result_id:"res-1", expected_result_cache_key:"key-a", expected_dataset_revision:"dataset-3",
    }), {sessionScopeKey:scopeA});
    expect(store.getReportDownloadScope(scopeA)).toBe(scopeA);
    expect(store.getReportDownloadScope(scopeB)).toBeNull();
    expect(store.getReportDownloadScope(null)).toBeNull();
    await expect(store.exportPptxReport(m.api, undefined, undefined, scopeB)).rejects.toThrow("confirmed session scope");
    expect(m.exportPptx).toHaveBeenCalledTimes(1);
    store.syncSourceOwner(source("b", scopeB));
    expect(store.getReportDownloadScope(scopeA)).toBeNull();
    expect(store.getSnapshot().reportConfig.lastReceipt).toBeNull();
  });

  it("does not export an analysis without a confirmed session owner", async () => {
    const store = new MagneticTexturesModuleStore();
    const m = mockApi();
    const api = {...m.api,getSessionScopeKey:()=>null} as ControlRoomApi;
    store.syncSourceOwner({kind:"standalone-file",id:"file:a",path:"/a.zarr",format:"zarr_v2",label:"A"});
    await expect(store.runAnalysis(api, "track")).rejects.toThrow("confirmed texture workspace scope");
    expect(m.submitJob).not.toHaveBeenCalled();
    const scope = "session=a&epoch=a%401&request_scope_epoch=api%3A1";
    const scopedApi = {...m.api,getSessionScopeKey:()=>scope} as ControlRoomApi;
    await store.runAnalysis(scopedApi, "track");
    expect(m.submitJob).toHaveBeenCalledWith(expect.objectContaining({operation:"track"}), {sessionScopeKey:scope});
    await expect(store.exportPptxReport(api, undefined, undefined, "session=b&epoch=b%401&request_scope_epoch=api%3A1"))
      .rejects.toThrow("confirmed session scope");
    expect(m.exportPptx).not.toHaveBeenCalled();
  });
  it("pins portable folder results to a confirmed empty workspace and rejects a later session", async () => {
    const store = new MagneticTexturesModuleStore();
    const m = mockApi();
    const api = {...m.api,getSessionScopeKey:()=>null,
      sessions:{list:async()=>({sessions:[],empty_texture_workspace_scope:"api:7"})}} as unknown as ControlRoomApi;
    store.syncSourceOwner({kind:"standalone-file",id:"file:a",path:"/a.zarr",format:"zarr_v2",label:"A"});
    await store.runAnalysis(api, "track");
    expect(m.submitJob).toHaveBeenCalledWith(expect.any(Object), {sessionScopeKey:"empty-texture=api:7"});
    expect(m.tracks).toHaveBeenCalledWith("res-1", expect.any(Object), {sessionScopeKey:"empty-texture=api:7"});
    await store.exportPptxReport(api, undefined, undefined, "empty-texture=api:7");
    expect(m.exportPptx).toHaveBeenCalledWith(expect.any(Object), {sessionScopeKey:"empty-texture=api:7"});
    expect(store.getReportDownloadScope("empty-texture=api:8")).toBeNull();
    await expect(store.exportPptxReport(api, undefined, undefined, "session=b&epoch=b&request_scope_epoch=api%3A8"))
      .rejects.toThrow("confirmed session scope");
  });

  it("registers among the 7 non-monolithic core manifests at order 58 (after Stage 4 retirement of analysis.postprocess) and lazily loads with 4 right tool panels and 6 commands", async () => {
    expect(CORE_ANALYZE_MODULE_MANIFESTS).toHaveLength(7);
    expect(
      CORE_ANALYZE_MODULE_MANIFESTS.some((m) => m.id === "analysis.postprocess"),
    ).toBe(false);
    const manifest = CORE_ANALYZE_MODULE_MANIFESTS.find(
      (m) => m.id === "analysis.magnetic-textures",
    );
    expect(manifest).toBeDefined();
    expect(manifest?.core).toBe(true);
    expect(manifest?.order).toBe(58);
    expect(manifest?.label).toBe("Magnetic Textures");

    const loaded = await ANALYZE_MODULE_REGISTRY.loadPlugin("analysis.magnetic-textures");
    expect(loaded.id).toBe("analysis.magnetic-textures");
    expect(loaded.RightToolPanels.map((p) => p.id)).toEqual([
      "classifier",
      "dynamics",
      "spatial",
      "export",
    ]);
    expect(loaded.commands.map((c) => c.id)).toEqual([
      "magnetic-textures.toggle-live-tracks",
      "magnetic-textures.classify-modes",
      "magnetic-textures.compare-doublet",
      "magnetic-textures.fit-thiele",
      "magnetic-textures.compute-bicoherence",
      "magnetic-textures.export-pptx",
    ]);
  });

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
      source:expect.objectContaining({kind:"saved_run",run_id:"a"}),object_id:"obj",operation:"track"}), {sessionScopeKey:"test-scope"});
    expect(m.tracks).toHaveBeenCalledTimes(2);
    expect(store.getSnapshot().tracks[0]?.points.map(p=>p.xM)).toEqual([3e-9,4e-9]);
    expect(store.getSnapshot().tracks[0]?.objectId).toBe("obj");
    await store.exportPptxReport(m.api, undefined, undefined, "test-scope");
    expect(m.exportPptx).toHaveBeenCalledWith(expect.objectContaining({result_id:"res-1"}), {sessionScopeKey:"test-scope"});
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
  it("does not apply an older analysis after a newer request", async () => {
    const store = new MagneticTexturesModuleStore();
    const m = mockApi();
    let release!: () => void;
    let started!: () => void;
    const pending = new Promise<void>(resolve => { release = resolve; });
    const waiting = new Promise<void>(resolve => { started = resolve; });
    const api = {...m.api,analysis:{...m.api.analysis,textures:{...m.api.analysis.textures,
      submitJob:async (request: {operation:string}) => ({job_id:request.operation,operation:request.operation,status:"completed",result_id:request.operation}),
      result:async (id:string) => {
        if (id === "track") { started(); await pending; }
        return normalizeTextureResultManifestWire({result_id:id,blocks:[],warnings:[],summary:{operation:id},
          completeness:{is_complete:true},provenance:{}});
      },
      tracks:async (id:string)=>({result_id:id,items:[],tracks:[],next_cursor:null}),
      events:async (id:string)=>({result_id:id,items:[],next_cursor:null}),
    }}} as unknown as ControlRoomApi;
    store.syncSourceOwner({kind:"saved-run",id:"saved:a",runId:"a",label:"A"});
    const old = store.runAnalysis(api,"track");
    await waiting;
    await store.runAnalysis(api,"lattice");
    release();
    await old;
    expect(store.getResultId()).toBe("lattice");
    expect(store.getSnapshot().reportConfig.resultId).toBe("lattice");
  });
  it("rejects a capture made after the selected result or view changed", async () => {
    const store = new MagneticTexturesModuleStore();
    const m = mockApi();
    store.syncSourceOwner({kind:"saved-run",id:"saved:a",runId:"a",label:"A"});
    await store.runAnalysis(m.api,"lattice");
    store.setDomain("lattice");
    const identity = store.getUiCaptureIdentity();
    expect(identity).not.toBeNull();
    store.setDomain("report");
    store.setUiCaptures([{slot_id:"view",label:"view",png_base64:"fixture",sha256:"a".repeat(64)}], identity!);
    expect(store.getUiCaptures()).toHaveLength(0);
  });
  it("labels measured three-magnon channels as candidates or rejected drive harmonics", () => {
    const channel = {f_pump_hz:3e9,f_1_hz:1e9,f_2_hz:2e9,b2_peak:0.9,
      m_pump:2,m_1:1,m_2:1,selection_rule_residual_hz:0,angular_momentum_conserved:true,
      confirmed_3ms:true,channel_kind:"spontaneous_3ms_candidate"};
    expect(threeMagnonChannelLabel(channel)).toBe("Selection-rule candidate");
    expect(threeMagnonChannelLabel({...channel,angular_momentum_conserved:null})).toBe("Selection-rule candidate");
    expect(threeMagnonChannelLabel({...channel,angular_momentum_conserved:false})).toBe("Unverified candidate");
    expect(threeMagnonChannelLabel({...channel,channel_kind:"driven_harmonic_artifact",
      confirmed_3ms:false})).toBe("Drive harmonic rejected");
    expect(threeMagnonChannelLabel({...channel,channel_kind:"phase_coupled_candidate",
      angular_momentum_conserved:null,confirmed_3ms:false})).toBe("Phase-coupled candidate");
    expect(threeMagnonChannelLabel({...channel,channel_kind:"unknown"})).toBe("Unverified candidate");
  });
  it("binds a waveguide result to its measured protocol", async () => {
    const store = new MagneticTexturesModuleStore();
    const m = mockApi();
    const manifest = normalizeTextureResultManifestWire({result_id:"res-1",blocks:[],warnings:[],
      summary:{protocol_provenance:{source_case:"W3"},times_s:[0,1e-9],s_m:[1e-9,2e-9],
        u_m:[0,0],edge_clearance_m:[3e-9,3e-9]},provenance:{}});
    const api = {...m.api,analysis:{...m.api.analysis,textures:{...m.api.analysis.textures,
      result:async()=>manifest}}} as unknown as ControlRoomApi;
    store.syncSourceOwner({kind:"saved-run",id:"saved:a",runId:"a",label:"A"});
    await store.runAnalysis(api,"waveguide");
    expect(store.getSnapshot().waveguide.measuredProtocol).toBe("W3");
    expect(store.getSnapshot().waveguide.activeProtocol).toBe("W3");
    store.setWaveguideProtocol("W2");
    expect(store.getSnapshot().waveguide.measuredProtocol).toBe("W3");
    expect(store.getSnapshot().waveguide.activeProtocol).toBe("W2");
  });
  it("keeps lattice edges aligned when a site lacks a position", async () => {
    const store = new MagneticTexturesModuleStore();
    const m = mockApi();
    const manifest = normalizeTextureResultManifestWire({result_id:"res-1",blocks:[],warnings:[],
      summary:{site_ids:["a","missing","c"],positions_m:[[0,0],null,[1e-9,0]],
        coordination_numbers:[6,6,6],is_boundary:[false,false,false],
        psi6_local:[{real:1,imag:0},null,{real:0,imag:1}],global_psi4_abs:0.7,
        edges:[{source_id:"a",target_id:"c",distance_m:1e-9}]},provenance:{}});
    const api = {...m.api,analysis:{...m.api.analysis,textures:{...m.api.analysis.textures,
      result:async()=>manifest}}} as unknown as ControlRoomApi;
    store.syncSourceOwner({kind:"saved-run",id:"saved:a",runId:"a",label:"A"});
    await store.runAnalysis(api,"lattice");
    const lattice = store.getSnapshot().lattice;
    expect(lattice.sites.map(s=>s.trackId)).toEqual(["a","c"]);
    expect(lattice.sites.map(s=>s.siteIndex)).toEqual([0,1]);
    expect(lattice.delaunayEdges).toEqual([[0,1]]);
    expect(lattice.sites[1]?.psi6Abs).toBe(1);
    expect(lattice.globalPsi4Abs).toBe(0.7);
  });
  it("does not claim a saved vector frame from live field availability alone", async () => {
    const store = new MagneticTexturesModuleStore();
    const m = mockApi();
    const api = {...m.api,analysis:{...m.api.analysis,textures:{...m.api.analysis.textures,
      createSubscription:async()=>({subscription_id:"sub",monitor_id:"mon"}),
      deleteSubscription:async()=>({deleted:true})}}} as unknown as ControlRoomApi;
    store.syncSourceOwner({kind:"active-study",id:"live:a",sessionId:"a",runId:"current",label:"A",status:"partial"});
    await store.startLive(api,"obj","mon",undefined,"session=a&epoch=e&request_scope_epoch=api%3A1");
    const frame = normalizeLiveTextureFrameWire({monitor_id:"mon",frame_id:"mon-f000000",sequence:0,
      source_time_s:1,field_available:true,track_samples:[sample("A",1,3e-9,0)],detections:[],events:[]});
    expect(frame.field_available).toBe(true);
    store.acceptLiveFrame(frame,"sub","session=a&epoch=e&request_scope_epoch=api%3A1");
    expect(store.getSnapshot().tracks).toHaveLength(1);
    expect(store.getSnapshot().hasSavedFieldFrames).toBe(false);
    await store.stopLive(api);
  });
  it("resets tracks and events on resubscription and rejects old frames and scopes", async () => {
    const store = new MagneticTexturesModuleStore();
    const m = mockApi();
    const createSubscription = vi.fn()
      .mockResolvedValueOnce({subscription_id:"sub-1",monitor_id:"mon"})
      .mockResolvedValueOnce({subscription_id:"sub-2",monitor_id:"mon"});
    const deleteSubscription = vi.fn(async () => ({deleted:true}));
    const api = {...m.api,analysis:{...m.api.analysis,textures:{...m.api.analysis.textures,
      createSubscription,deleteSubscription}}} as unknown as ControlRoomApi;
    const scope = "session=a&epoch=e&request_scope_epoch=api%3A1";
    store.syncSourceOwner({kind:"active-study",id:"live:a",sessionId:"a",runId:"current",label:"A",status:"partial"});
    const listener = vi.fn();
    const unsubscribe = store.subscribe(listener);
    await store.startLive(api,"obj","mon",undefined,scope);
    const frame = normalizeLiveTextureFrameWire({monitor_id:"mon",frame_id:"mon-f000000",sequence:0,
      source_time_s:1,track_samples:[sample("A",1,3e-9,0)],detections:[],
      events:[{event_id:"event-1",kind:"birth"}]});
    store.acceptLiveFrame(frame,"sub-1",scope);
    expect(store.getSnapshot().tracks).toHaveLength(1);
    expect(store.getSnapshot().events).toHaveLength(1);
    await store.startLive(api,"obj","mon",undefined,scope);
    expect(store.getSnapshot().tracks).toHaveLength(0);
    expect(store.getSnapshot().events).toHaveLength(0);
    expect(store.getLastLiveSequence()).toBe(-1);
    expect(store.getLiveSubscriptionId()).toBe("sub-2");
    expect(deleteSubscription).toHaveBeenCalledWith("sub-1",{sessionScopeKey:scope});
    store.acceptLiveFrame(frame,"sub-1",scope);
    store.acceptLiveFrame(frame,"sub-2","other-scope");
    expect(store.getSnapshot().tracks).toHaveLength(0);
    store.acceptLiveFrame(frame,"sub-2",scope);
    expect(store.getSnapshot().tracks).toHaveLength(1);
    expect(listener).toHaveBeenCalled();
    unsubscribe();
    await store.stopLive(api);
  });

  it("clears a faulted monitor and rejects in-flight frames until it resumes", async () => {
    const store = new MagneticTexturesModuleStore();
    const m = mockApi();
    const api = {...m.api,analysis:{...m.api.analysis,textures:{...m.api.analysis.textures,
      createSubscription:async()=>({subscription_id:"sub",monitor_id:"mon"}),
      deleteSubscription:async()=>({deleted:true})}}} as unknown as ControlRoomApi;
    store.syncSourceOwner({kind:"active-study",id:"live:a",sessionId:"a",runId:"current",label:"A",status:"partial"});
    await store.startLive(api,"obj","mon",undefined,"scope");
    const frame = normalizeLiveTextureFrameWire({monitor_id:"mon",frame_id:"mon-f000000",sequence:0,
      source_time_s:1,track_samples:[sample("A",1,3e-9,0)],detections:[],events:[]});
    store.acceptLiveFrame(frame,"sub","scope");
    store.failLiveMonitor("sub","Detector failed");
    expect(store.getSnapshot().tracks).toHaveLength(0);
    expect(store.getSnapshot().statusMessage).toBe("Detector failed");
    store.acceptLiveFrame(frame,"sub","scope");
    expect(store.getSnapshot().tracks).toHaveLength(0);
    store.resumeLiveMonitor("sub");
    store.acceptLiveFrame(frame,"sub","scope");
    expect(store.getSnapshot().tracks).toHaveLength(1);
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
  it.each(["matching", "missing", "different clock"] as const)(
    "retains successful members and checks %s population evidence before comparing a sweep", async (evidence) => {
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
      const submitJob = vi.fn(async (request:{source:{path:string};operation:string})=>{
        if (request.source.path.includes("b.zarr")) throw new Error("unreadable member");
        return {job_id:request.source.path,operation:request.operation,status:"completed",result_id:request.source.path};
      });
      const api = {...m.api, getSessionScopeKey:()=>"test-scope",analysis:{...m.api.analysis,textures:{...m.api.analysis.textures,submitJob,
        result:async(id:string)=>normalizeTextureResultManifestWire({result_id:id,blocks:[],warnings:[],
          completeness:{is_complete:true},support:{object_id:"film",plane:"xy",slice_coordinate_m:0},
          summary:{population_window_drift:evidence === "missing" ? undefined : {
            available:true, method:"population_centroid_linear_fit", steady_state_verified:false,
            start_s:0, end_s:2e-12, sample_count:3,
            time_grid_sha256:(evidence === "different clock" && id.endsWith("c.zarr") ? "c" : "a").repeat(64),
            object_counts:[{object_id:"film", texture_class:"skyrmion", count:1}],
            velocity_m_s:[2,0], speed_m_s:2,
          }},provenance:{}}),
        tracks:async(id:string)=>({result_id:id,items:[
          sample("A",0,3e-9,0),sample("A",1e-12,3.002e-9,1),sample("A",2e-12,3.004e-9,2),
        ],tracks:[],next_cursor:null}),
        events:async(id:string)=>({result_id:id,items:[],next_cursor:null})},reports:{exportPptx}}} as unknown as ControlRoomApi;
      const store = new MagneticTexturesModuleStore();
      store.syncSourceOwner(source);
      await store.runAnalysis(api,"track");
      expect(store.getSnapshot().sweepRows.map(r=>r.status)).toEqual(["ok","failed","ok"]);
      expect(store.getSnapshot().sweepRows[1]?.error).toBe("unreadable member");
      await store.exportPptxReport(api, undefined, undefined, "test-scope");
      expect(exportPptx).toHaveBeenCalledWith(expect.objectContaining({
        result_id:"/sweep/a.zarr",comparison_result_ids:evidence === "matching" ? ["/sweep/c.zarr"] : []}), {sessionScopeKey:"test-scope"});
      if (evidence !== "matching") {
        await expect(store.exportPptxReport(api, undefined, ["/sweep/c.zarr"], "test-scope")).rejects.toThrow("comparable");
        expect(exportPptx).toHaveBeenCalledTimes(1);
      }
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
