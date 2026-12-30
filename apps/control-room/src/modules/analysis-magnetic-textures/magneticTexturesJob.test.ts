import { describe, expect, it, vi } from "vitest";

import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";

import { MagneticTexturesModuleStore } from "./magneticTexturesStore";

describe("magnetic texture job ownership", () => {
  it("uses the observed terminal result and never polls the job endpoint", async () => {
    const store = new MagneticTexturesModuleStore();
    const getJob = vi.fn();
    const result = vi.fn(async () => { throw new Error("result requested"); });
    const api = {getSessionScopeKey:()=>"test-scope",analysis:{textures:{
      submitJob:async () => ({job_id:"job-1",operation:"track",status:"queued"}),
      getJob,result,
    }}} as unknown as ControlRoomApi;
    store.syncSourceOwner({kind:"saved-run",id:"saved:a",runId:"a",label:"A"});
    const running = store.runAnalysis(api, "track");
    await Promise.resolve();
    expect(store.jobObserver.getSnapshot()).toHaveLength(1);
    expect(getJob).not.toHaveBeenCalled();
    store.jobObserver.update("job-1", {job_id:"job-1",operation:"track",status:"completed",result_id:"result-1"}, "test-scope");
    await expect(running).rejects.toThrow("result requested");
    expect(result).toHaveBeenCalledWith("result-1", {sessionScopeKey:"test-scope"});
    expect(getJob).not.toHaveBeenCalled();
  });

  it("detaches a pending job when the source changes and ignores its later result", async () => {
    const store = new MagneticTexturesModuleStore();
    const result = vi.fn();
    const api = {getSessionScopeKey:()=>"test-scope",analysis:{textures:{
      submitJob:async () => ({job_id:"job-1",operation:"track",status:"running"}),
      result,
    }}} as unknown as ControlRoomApi;
    store.syncSourceOwner({kind:"saved-run",id:"saved:a",runId:"a",label:"A"});
    const running = store.runAnalysis(api, "track");
    await Promise.resolve();
    expect(store.jobObserver.getSnapshot()).toHaveLength(1);
    store.syncSourceOwner({kind:"saved-run",id:"saved:b",runId:"b",label:"B"});
    await running;
    expect(store.jobObserver.getSnapshot()).toHaveLength(0);
    store.jobObserver.update("job-1", {job_id:"job-1",operation:"track",status:"completed",result_id:"old"});
    expect(result).not.toHaveBeenCalled();
    expect(store.getResultId()).toBeNull();
  });
});
