import { describe, expect, it, vi } from "vitest";
import type { AnalysisPersistenceAdapter, AnalysisSource, SavedAnalysisRecord } from "@/kernel/analysis";
import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import { MagneticTexturesModuleStore } from "./magneticTexturesStore";
import { buildTextureReviewPythonScript, readTextureReview, resolveTextureReviewSource } from "./textureReviewPersistence";

const source: AnalysisSource = {kind:"saved-run", id:"saved:a", runId:"a", folderPath:"/data/a", label:"A"};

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
  const api = {analysis:{textures:{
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
    const mockApi = {...api, analysis:{...api.analysis, postprocessing:{definitions},
      textures:{...textures, async result(id: string) {
        return {...await textures.result(id), revision:"cache-" + sceneRevision,
          source_id:"session:s:e1", support:{plane:"xy",object_id:"obj",origin_m:[0,0,0]},
          provenance:{field_revision:fieldRevision,mesh_revision:"3",resolved_execution:"fdm:cpu",discretization:"fdm"}};
      }}}} as unknown as ControlRoomApi;
    const live: AnalysisSource = {kind:"active-study", id:"active-study:s:current", sessionId:"s",
      runId:"current",status:"partial",label:"Live"};
    const first = new MagneticTexturesModuleStore();
    first.syncSourceOwner(live);
    await first.loadSavedTrackReview(mockApi);
    await first.runAnalysis(mockApi, "track", {object_id:"obj"});
    first.selectTrackAndFrame({trackId:"B",frameIndex:0});
    expect(first.canSaveTrackSelection()).toBe(true);
    await first.saveTrackSelection(mockApi);
    expect(sceneRevision).toBe(2);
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
    })}));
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
