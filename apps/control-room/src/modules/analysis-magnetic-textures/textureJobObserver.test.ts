import { describe, expect, it } from "vitest";

import type { TextureAnalysisJobAcceptedV2, TextureAnalysisJobStatusResourceV2 } from "@/kernel/api/apiTypes";

import { TextureJobObserver } from "./textureJobObserver";

const job: TextureAnalysisJobAcceptedV2 = {job_id:"job-1",operation:"track",status:"queued"};
const status = (patch: Partial<TextureAnalysisJobStatusResourceV2> = {}): TextureAnalysisJobStatusResourceV2 =>
  ({job_id:"job-1",operation:"track",status:"completed",result_id:"result-1",...patch});

describe("texture job resource observation", () => {
  it("keeps identical job IDs in different session epochs independent", async () => {
    const observer = new TextureJobObserver();
    const a = observer.wait(job, new AbortController().signal, "scope-a");
    const b = observer.wait(job, new AbortController().signal, "scope-b");
    observer.update(job.job_id, {job_id:job.job_id,operation:job.operation,status:"completed",result_id:"a"}, "scope-a");
    await expect(a).resolves.toMatchObject({result_id:"a"});
    expect(observer.getSnapshot()).toHaveLength(1);
    observer.update(job.job_id, {job_id:job.job_id,operation:job.operation,status:"completed",result_id:"b"}, "scope-b");
    await expect(b).resolves.toMatchObject({result_id:"b"});
  });

  it("waits for the terminal resource and shares the subscription across consumers", async () => {
    const observer = new TextureJobObserver();
    const a = observer.wait(job, new AbortController().signal);
    const b = observer.wait(job, new AbortController().signal);
    expect(observer.getSnapshot()).toEqual([{...job,sessionScopeKey:null}]);
    observer.update("job-1", status({status:"running",result_id:null}));
    expect(observer.getSnapshot()).toEqual([{...job,sessionScopeKey:null}]);
    observer.update("job-1", status());
    expect(await a).toEqual(status());
    expect(await b).toEqual(status());
    expect(observer.getSnapshot()).toEqual([]);
  });

  it("rejects a changed identity or failed job without publishing a result", async () => {
    for (const invalid of [status({job_id:"other"}), status({operation:"lattice"}),
      status({status:"failed",error_message:"worker failed",result_id:null}), status({result_id:null})]) {
      const observer = new TextureJobObserver();
      const pending = observer.wait(job, new AbortController().signal);
      observer.update(job.job_id, invalid);
      await expect(pending).rejects.toThrow();
      expect(observer.getSnapshot()).toEqual([]);
    }
  });

  it("removes abandoned observers without cancelling another consumer or server job", async () => {
    const observer = new TextureJobObserver();
    const controller = new AbortController();
    const a = observer.wait(job, controller.signal);
    const b = observer.wait(job, new AbortController().signal);
    controller.abort();
    await expect(a).rejects.toThrow("cancelled");
    expect(observer.getSnapshot()).toEqual([{...job,sessionScopeKey:null}]);
    observer.update(job.job_id, status());
    await expect(b).resolves.toEqual(status());
  });
});
