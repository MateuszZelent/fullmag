import { describe, expect, it, vi } from "vitest";
import { buildActiveStudySourceId } from "@/kernel/analysis";
import type { AnalysisPersistenceAdapter, AnalysisSource, SavedAnalysisRecord } from "@/kernel/analysis";
import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import { MagneticTexturesModuleStore } from "./magneticTexturesStore";
import { buildTextureReviewPythonScript, readTextureReview, resolveTextureReviewSource } from "./textureReviewPersistence";

const source: AnalysisSource = {kind:"saved-run", id:"saved:a", runId:"a", folderPath:"/data/a", label:"A"};

function sessionScope(id: string) {
  return `session=${encodeURIComponent(id)}&epoch=${encodeURIComponent(id + "@1")}&request_scope_epoch=api%3A1`;
}

function liveSource(id: string): AnalysisSource {
  return {kind:"active-study", id:buildActiveStudySourceId({sessionId:id,sessionScopeKey:sessionScope(id),runId:"current"}),
    sessionId:id,runId:"current",status:"partial",label:id};
}

function persistence() {
  const records = new Map<string, SavedAnalysisRecord>();
  const adapter: AnalysisPersistenceAdapter = {
    scope:"folder-sidecar",
    async listRecords() { return [...records.values()]; },
    async saveRecord(_source, record) { records.set(record.recordId, record); return record; },
    async deleteRecord(_source, id) { records.delete(id); },
  };
  return {adapter, records};
}

function analysisApi(baseId = "base") {
  const submitJob = vi.fn(async (request: {operation: string; parameters: Record<string, unknown>}) => ({
    job_id:"job", operation:request.operation, status:"completed", result_id:request.parameters.overrides ? "corrected" : baseId,
  }));
  const items = ["A","B"].map((id, i)=>({track_id:id,segment_id:id + "-seg",frame_id:"f0",
    detection_id:"d" + i,sequence:0,time_s:1,wrapped_m:[i * 1e-9,0],unwrapped_m:[i * 1e-9,0],
    velocity_m_s:null,quality_code:"ok"}));
  const api = {getSessionScopeKey:()=>sessionScope("saved"),analysis:{textures:{
    submitJob,
    async result(id: string) { return {result_id:id,revision:id,blocks:[],warnings:[],summary:{operation:"track"},provenance:{}}; },
    async tracks(id: string) { return {result_id:id,revision:"1",items,tracks:[
      {track_id:"A",object_id:"obj"},{track_id:"B",object_id:"obj"}],next_cursor:null}; },
    async events(id: string) { return {result_id:id,revision:"1",items:[
      {event_id:"event",kind:"merged_detection",status:"confirmed",t_begin_s:1,t_end_s:1,
        before_ids:["B"],after_ids:["A"],confidence:null}],next_cursor:null}; },
  }}} as unknown as ControlRoomApi;
  return {api, submitJob};
}

describe("magnetic texture track review persistence", () => {
  it("saves a selection without manufacturing an event correction or changing source data", async () => {
    const {adapter, records} = persistence();
    const {api, submitJob} = analysisApi();
    const first = new MagneticTexturesModuleStore();
    first.syncSourceOwner(source);
    expect(first.canSaveTrackSelection()).toBe(false);
    await first.loadSavedTrackReview(api, adapter);
    await first.runAnalysis(api, "track", {object_id:"obj"});
    first.selectTrackAndFrame({trackId:"B",frameIndex:0});
    expect(first.canSaveTrackSelection()).toBe(true);
    await first.saveTrackSelection(api);
    expect(submitJob).toHaveBeenCalledTimes(1);
    expect(readTextureReview([...records.values()], source.id)).toMatchObject({
      corrections:[], eventIds:[], focusedTrackId:"B", frameIndex:0,
    });
    const reopened = new MagneticTexturesModuleStore();
    reopened.syncSourceOwner(source);
    await reopened.loadSavedTrackReview(api, adapter);
    await reopened.restoreSavedTrackReview(api);
    expect(reopened.getSnapshot().focusedTrackId).toBe("B");
    expect(submitJob).toHaveBeenCalledTimes(2);
    expect(submitJob.mock.calls.at(-1)?.[0].parameters).not.toHaveProperty("overrides");
  });

  it("saves a live-scene review and reopens it after the scene cache key changes", async () => {
    const {api} = analysisApi();
    const records = new Map<string, Record<string, unknown>>();
    let sceneRevision = 1;
    let fieldRevision = "7";
    const definitions = {
      async list() { return {scene_revision:sceneRevision, definitions:[...records.values()]}; },
      async create(req: {definition: Record<string, unknown>}) {
        records.set(String(req.definition.definition_id), req.definition);
        sceneRevision++;
        return {definition:req.definition};
      },
      async patch(id: string, req: {definition: Record<string, unknown>}) {
        records.set(id, req.definition);
        sceneRevision++;
        return {definition:req.definition};
      },
    };
    const textures = api.analysis.textures;
    const mockApi = {...api, getSessionScopeKey:()=>sessionScope("s"), analysis:{...api.analysis, postprocessing:{definitions},
      textures:{...textures, async result(id: string) {
        return {...await textures.result(id), revision:"cache-" + sceneRevision,
          source_id:"session:s:e1", sourceIdentity:{kind:"active_session",sourceId:"session:s:e1",
            stageId:"stage",datasetId:"monitor",portableSha256:"a".repeat(64),execution:"fdm-cpu"},
          support:{plane:"xy",object_id:"obj",origin_m:[0,0,0]},
          provenance:{field_revision:fieldRevision,mesh_revision:"3",resolved_execution:"fdm:cpu",discretization:"fdm"}};
      }}}} as unknown as ControlRoomApi;
    const live = liveSource("s");
    const first = new MagneticTexturesModuleStore();
    first.syncSourceOwner(live);
    await first.loadSavedTrackReview(mockApi);
    await first.runAnalysis(mockApi, "track", {object_id:"obj"});
    first.selectTrackAndFrame({trackId:"B",frameIndex:0});
    expect(first.canSaveTrackSelection()).toBe(true);
    await first.saveTrackSelection(mockApi);
    expect(sceneRevision).toBe(3);
    const script = first.getTrackReviewPythonScript();
    expect(script).toContain("request['inline_payload'] = snapshot");
    expect(script).toContain("Active snapshot source, field or mesh revision differs");
    expect(script).toContain("--undo");

    const reopened = new MagneticTexturesModuleStore();
    reopened.syncSourceOwner(live);
    await reopened.loadSavedTrackReview(mockApi);
    await reopened.restoreSavedTrackReview(mockApi);
    expect(reopened.getSnapshot().focusedTrackId).toBe("B");

    fieldRevision = "8";
    const changed = new MagneticTexturesModuleStore();
    changed.syncSourceOwner(live);
    await changed.loadSavedTrackReview(mockApi);
    await expect(changed.restoreSavedTrackReview(mockApi)).rejects.toThrow("source result has changed");
  });

  it("rebinds a reopened scene to new session IDs, retaining settings and review history", async () => {
    const {adapter, records} = persistence();
    let session = "one";
    let offset = 0;
    const submitJob = vi.fn(async (request: {operation:string; parameters:Record<string,unknown>}) => ({
      job_id:"job",operation:request.operation,status:"completed",result_id:request.parameters.overrides ? "corrected" : "base",
    }));
    const api = {getSessionScopeKey:()=>sessionScope(session),analysis:{textures:{submitJob,
      async result(id:string) { return {result_id:id,revision:session,source_id:"session:"+session,
        sourceIdentity:{kind:"active_session",sourceId:"session:"+session,stageId:"stage",datasetId:"monitor",
          portableSha256:offset === 0 ? "a".repeat(64) : "b".repeat(64),execution:"fdm-cpu"},
        support:{plane:"xy",object_id:"obj",origin_m:[0,0,0]},blocks:[],warnings:[],summary:{operation:"track"},
        provenance:{field_revision:session,mesh_revision:null,resolved_execution:"fdm:cpu",discretization:"fdm"}}; },
      async tracks(id:string) { return {result_id:id,revision:session,next_cursor:null,
        tracks:["A","B"].map(t=>({track_id:session+t,object_id:"obj"})),
        items:["A","B"].map((t,i)=>({analysis_id:session,track_id:session+t,segment_id:session+t+"seg",
          frame_id:session+"frame",detection_id:session+t+"det",sequence:0,time_s:1,
          wrapped_m:[i*1e-9+offset,0],unwrapped_m:[i*1e-9+offset,0],velocity_m_s:null,quality_code:"ok"}))}; },
      async events(id:string) { return {result_id:id,revision:session,next_cursor:null,items:[
        {event_id:session+"event",kind:"merged_detection",status:"confirmed",t_begin_s:1,t_end_s:1,
          before_ids:[session+"B"],after_ids:[session+"A"],confidence:null,reason_codes:[]}]}; },
    }}} as unknown as ControlRoomApi;
    const live = liveSource;
    const first = new MagneticTexturesModuleStore();
    first.syncSourceOwner(live(session));
    await first.loadSavedTrackReview(api,adapter);
    first.setDomain("modes");
    first.patchDynamicsConfig({savgolWindow:11});
    await first.saveWorkspaceSettings(api);
    await first.runAnalysis(api,"track",{object_id:"obj"});
    first.selectTrackAndFrame({trackId:"oneB",frameIndex:0});
    await first.overrideEventLink(api,"oneevent","oneB","Crossing inspected");
    await first.undoEventOverride(api,"oneevent");
    expect(first.getReviewHistory().map(h=>h.action)).toEqual(["apply","undo"]);
    expect(submitJob).toHaveBeenCalledWith(expect.objectContaining({operation:"track"}), {sessionScopeKey:sessionScope("one")});

    session = "two";
    const reopened = new MagneticTexturesModuleStore();
    reopened.syncSourceOwner(live(session));
    await reopened.loadSavedTrackReview(api,adapter);
    expect(reopened.getSnapshot().activeDomain).toBe("modes");
    expect(reopened.getSnapshot().dynamicsConfig.savgolWindow).toBe(11);
    await reopened.restoreSavedTrackReview(api);
    expect(submitJob).toHaveBeenLastCalledWith(expect.objectContaining({operation:"track"}), {sessionScopeKey:sessionScope("two")});
    expect(reopened.getSnapshot().focusedTrackId).toBe("twoB");
    expect(reopened.getReviewHistory().map(h=>h.action)).toEqual(["apply","undo"]);
    expect([...records.values()].filter(r=>r.schemaVersion === "analysis.magnetic-textures.workspace-settings.v1")).toHaveLength(1);
    expect(reopened.getAnalysisHistory().length).toBeGreaterThan(0);
    const recipe = reopened.getAnalysisHistory().find(r=>r.operation === "track");
    expect(recipe).toBeDefined();
    if (!recipe) throw new Error("Missing saved recipe");
    await reopened.replayAnalysisRecipe(api, recipe.recordId);

    offset = 1e-8;
    session = "three";
    const changed = new MagneticTexturesModuleStore();
    changed.syncSourceOwner(live(session));
    await changed.loadSavedTrackReview(api,adapter);
    const before = submitJob.mock.calls.length;
    await expect(changed.replayAnalysisRecipe(api, recipe.recordId)).rejects.toThrow("source or execution has changed");
    expect(changed.getSnapshot().reportResults).toEqual([]);
    await expect(changed.restoreSavedTrackReview(api)).rejects.toThrow("source result has changed");
    expect(submitJob.mock.calls.length).toBe(before+2);
    expect(changed.getSnapshot().eventLinkOverrides).toEqual({});
  });

  it("rebinds saved corrections only to uniquely matching measured tracks and events", async () => {
    const {adapter} = persistence();
    let prefix = "old";
    const {api:base} = analysisApi();
    const api = {...base,getSessionScopeKey:()=>sessionScope(prefix),analysis:{...base.analysis,textures:{...base.analysis.textures,
      async result(id:string) { return {...await base.analysis.textures.result(id),source_id:"session:"+prefix,
        sourceIdentity:{kind:"active_session",sourceId:"session:"+prefix,stageId:"stage",datasetId:"monitor",
          portableSha256:"a".repeat(64),execution:"fdm-cpu"},
        support:{plane:"xy",object_id:"obj",origin_m:[0,0,0]},
        provenance:{field_revision:prefix,mesh_revision:prefix,resolved_execution:"fdm:cpu",discretization:"fdm"}}; },
      async tracks(id:string) { const page = await base.analysis.textures.tracks(id);
        return {...page,tracks:page.tracks?.map(t=>({...t,track_id:prefix+t.track_id})),
          items:page.items.map(t=>({...t,track_id:prefix+t.track_id,segment_id:prefix+t.segment_id,
            frame_id:prefix+t.frame_id,detection_id:prefix+t.detection_id}))}; },
      async events(id:string) { const page = await base.analysis.textures.events(id);
        return {...page,items:page.items.map(e=>({...e,event_id:prefix+e.event_id,
          before_ids:e.before_ids.map(t=>prefix+t),after_ids:e.after_ids.map(t=>prefix+t),reason_codes:[]}))}; },
    }}} as unknown as ControlRoomApi;
    const live = liveSource;
    const first = new MagneticTexturesModuleStore();
    first.syncSourceOwner(live(prefix));
    await first.loadSavedTrackReview(api,adapter);
    await first.runAnalysis(api,"track",{object_id:"obj"});
    await first.overrideEventLink(api,"oldevent","oldB","Reviewed");
    prefix = "new";
    const reopened = new MagneticTexturesModuleStore();
    reopened.syncSourceOwner(live(prefix));
    await reopened.loadSavedTrackReview(api,adapter);
    await reopened.restoreSavedTrackReview(api);
    expect(reopened.getSnapshot().eventLinkOverrides).toEqual({newevent:"newB"});
    expect(reopened.getReviewHistory()[0]?.correction.reason).toBe("Reviewed");
  });

  it("restores justified corrections and selection after reopening and persists undo", async () => {
    const {adapter, records} = persistence();
    const {api, submitJob} = analysisApi();
    const first = new MagneticTexturesModuleStore();
    first.syncSourceOwner(source);
    await first.loadSavedTrackReview(api, adapter);
    await first.runAnalysis(api, "track", {object_id:"obj"});
    first.selectTrackAndFrame({trackId:"B",frameIndex:0});
    await first.overrideEventLink(api, "event", "B", "Reviewed the crossing");
    expect(records.size).toBe(1);
    expect(readTextureReview([...records.values()], source.id)?.corrections[0]).toMatchObject({
      from_track_id:"A",to_track_id:"B",from_sequence:0,reason:"Reviewed the crossing",
    });

    const reopened = new MagneticTexturesModuleStore();
    reopened.syncSourceOwner(source);
    await reopened.loadSavedTrackReview(api, adapter);
    expect(reopened.getSnapshot().hasSavedTrackReview).toBe(true);
    await reopened.restoreSavedTrackReview(api);
    expect(submitJob).toHaveBeenLastCalledWith(expect.objectContaining({parameters:expect.objectContaining({
      object_id:"obj",overrides:[expect.objectContaining({reason:"Reviewed the crossing"})],
    })}), {sessionScopeKey:sessionScope("saved")});
    expect(reopened.getSnapshot().focusedTrackId).toBe("B");
    expect(reopened.getSnapshot().eventLinkOverrides).toEqual({event:"B"});
    await reopened.undoEventOverride(api, "event");
    expect(reopened.getSnapshot().eventLinkOverrides).toEqual({});
    expect(readTextureReview([...records.values()], source.id)?.corrections).toEqual([]);

    const afterUndo = new MagneticTexturesModuleStore();
    afterUndo.syncSourceOwner(source);
    await afterUndo.loadSavedTrackReview(api, adapter);
    await afterUndo.restoreSavedTrackReview(api);
    expect(afterUndo.getSnapshot().focusedTrackId).toBe("B");
    expect(afterUndo.getSnapshot().eventLinkOverrides).toEqual({});
    expect(submitJob.mock.calls.at(-1)?.[0].parameters).not.toHaveProperty("overrides");
  });

  it("never applies a saved correction to a different base result or source", async () => {
    const {adapter, records} = persistence();
    const original = analysisApi();
    const first = new MagneticTexturesModuleStore();
    first.syncSourceOwner(source);
    await first.loadSavedTrackReview(original.api, adapter);
    await first.runAnalysis(original.api, "track", {object_id:"obj"});
    await first.overrideEventLink(original.api, "event", "B", "Manual review");
    expect(readTextureReview([...records.values()], "saved:other")).toBeNull();

    const changed = analysisApi("changed-base");
    const reopened = new MagneticTexturesModuleStore();
    reopened.syncSourceOwner(source);
    await reopened.loadSavedTrackReview(changed.api, adapter);
    await expect(reopened.restoreSavedTrackReview(changed.api)).rejects.toThrow("source result has changed");
    expect(changed.submitJob).toHaveBeenCalledTimes(1);
    expect(changed.submitJob.mock.calls[0][0].parameters).not.toHaveProperty("overrides");
    expect(reopened.getSnapshot().eventLinkOverrides).toEqual({});
  });

  it("requires matching run, session and project ownership to resolve a saved folder", async () => {
    const saved: AnalysisSource = {kind:"saved-run",id:"project:p:r",runId:"r",sessionId:"s",projectId:"p",label:"R"};
    const run = vi.fn(async () => ({run_id:"r",session_id:"s",artifact_dir:"/results/r"}));
    const getRun = vi.fn(async () => ({project_id:"p",run_id:"r"}));
    const api = {simulation:{run},persistence:{projects:{getRun}},getBaseUrl:()=> "http://localhost:8081"} as unknown as ControlRoomApi;
    await expect(resolveTextureReviewSource(api, saved)).resolves.toMatchObject({id:saved.id,folderPath:"/results/r"});
    getRun.mockResolvedValueOnce({project_id:"other",run_id:"r"});
    await expect(resolveTextureReviewSource(api, saved)).resolves.toBeNull();
    run.mockResolvedValueOnce({run_id:"r",session_id:"other",artifact_dir:"/results/r"});
    await expect(resolveTextureReviewSource(api, saved)).resolves.toBeNull();
    run.mockResolvedValueOnce({run_id:"r",session_id:"s",artifact_dir:"/results/../other"});
    await expect(resolveTextureReviewSource(api, saved)).resolves.toBeNull();
    await expect(resolveTextureReviewSource(api, {...saved,apiBaseUrl:"http://other:8081",folderPath:"/other"})).resolves.toBeNull();
  });

  it("exports the original request, justification and an explicit undo option", async () => {
    const {adapter, records} = persistence();
    const {api} = analysisApi();
    const store = new MagneticTexturesModuleStore();
    store.syncSourceOwner(source);
    await store.loadSavedTrackReview(api, adapter);
    await store.runAnalysis(api, "track", {object_id:"obj"});
    await store.overrideEventLink(api, "event", "B", "Reviewed crossing");
    const review = readTextureReview([...records.values()], source.id);
    expect(review).not.toBeNull();
    if (!review) throw new Error("Missing review");
    const script = buildTextureReviewPythonScript(review, {kind:"artifact_path",path:"/data/a"});
    expect(script).toContain("--undo");
    expect(script).toContain("Reviewed crossing");
    expect(script).toContain("/data/a");
    expect(script).toContain("if not args.undo:");
    expect(script).toContain("execute_texture_analysis_job(request)");
  });

  it("rejects malformed or unjustified persisted corrections", async () => {
    const {adapter, records} = persistence();
    const {api} = analysisApi();
    const store = new MagneticTexturesModuleStore();
    store.syncSourceOwner(source);
    await store.loadSavedTrackReview(api, adapter);
    await store.runAnalysis(api, "track");
    await store.overrideEventLink(api, "event", "B", "Manual review");
    const record = [...records.values()][0];
    const correction = (record.payload.corrections as Record<string, unknown>[])[0];
    const invalid = {...record, payload:{...record.payload,corrections:[{...correction,reason:" "}] }};
    expect(readTextureReview([invalid], source.id)).toBeNull();
  });
});
