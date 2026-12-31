import test from "node:test";
import assert from "node:assert/strict";
import { enrichTexturePresentations, installTextureOverlayPresentationProbe } from "./texture-overlay-presentation.mjs";

function fakeBrowser() {
  let time = 0, serial = 0, callback, disconnected = false;
  const frames = new Map(), listeners = new Map();
  const scene = {nodeType:1,isConnected:true,dataset:{textureOverlay:"live:m:f0",textureMarkerCount:"2"},
    parentElement:null,querySelector:()=>canvas,contains:()=>true};
  const canvas = {nodeType:1,parentElement:scene,width:400,height:300,
    getBoundingClientRect:()=>({left:0,top:0,right:400,bottom:300,width:400,height:300})};
  const document = {visibilityState:"visible",documentElement:scene,querySelector:()=>scene,
    addEventListener:(name,fn)=>listeners.set(name,fn),removeEventListener:name=>listeners.delete(name)};
  const env = {document,innerWidth:1000,innerHeight:800,
    Date:{now:()=>1000+time},performance:{timeOrigin:1000,now:()=>time},
    getComputedStyle:node=>({display:node.hidden?"none":"block",visibility:"visible",opacity:"1"}),
    requestAnimationFrame:fn=>{frames.set(++serial,fn); return serial;},
    cancelAnimationFrame:id=>frames.delete(id),
    MutationObserver:class {constructor(fn){callback=fn;} observe(){} disconnect(){disconnected=true;}}};
  return {env,scene,frames,listeners, get disconnected(){return disconnected;},
    mutate:()=>callback([{target:scene}]),
    tick:()=>{time+=16; const pending=[...frames.values()]; frames.clear(); for (const fn of pending) fn();}};
}

test("records only a stable visible overlay after two animation frames and cleans up", () => {
  const b = fakeBrowser();
  const probe = installTextureOverlayPresentationProbe({limit:2}, b.env);
  b.tick();
  b.scene.dataset.textureOverlay = "live:m:f1"; b.mutate();
  b.tick(); b.tick();
  b.scene.dataset.textureOverlay = "live:m:f2"; b.mutate();
  b.scene.hidden = true; b.tick(); b.tick();
  b.scene.hidden = false; b.mutate(); b.tick(); b.tick();
  b.scene.dataset.textureOverlay = "live:m:f3"; b.mutate(); b.tick(); b.tick();
  const result = probe.stop();
  assert.equal(result.basis, "two_request_animation_frames");
  assert.equal(result.dropped, 1);
  assert.deepEqual(result.presentations.map(p=>p.overlay_id), ["live:m:f2","live:m:f3"]);
  assert.ok(result.presentations.every(p=>p.visible && p.presented_perf_unix_ms >= p.dom_received_perf_unix_ms));
  assert.equal(b.disconnected, true);
  assert.equal(b.frames.size, 0);
  assert.equal(b.listeners.size, 0);
});

test("post-observation reads are bounded, deduplicated and require matching identity", async () => {
  const calls = [];
  const samples = ["f0","f0","f1","f2","f3"].map(f=>({overlay_id:"live:m:"+f}));
  const identity = {monitorId:"m",sessionId:"s",sessionEpoch:1,generationId:"g",segmentId:0,objectId:"o"};
  const enriched = await enrichTexturePresentations(samples, identity, async (m,f) => {
    calls.push([m,f]);
    if (f === "f1") return {status:404};
    if (f === "f2") return {status:200,data:{monitor_id:m,frame_id:f,session_id:"s",session_epoch:2,
      domain_generation_id:"g",segment_id:0,support:{object_id:"o"},source_step:2,source_time_s:2}};
    if (f === "f3") throw Error("offline");
    return {status:200,data:{monitor_id:m,frame_id:f,session_id:"s",session_epoch:1,
      domain_generation_id:"g",segment_id:0,support:{object_id:"o"},source_step:0,source_time_s:0,
      handoff_unix_ms:900,published_at_unix_ms:901}};
  });
  assert.equal(calls.length, 4);
  assert.deepEqual(enriched.map(p=>p.frame_read_status), ["available","available","not_retained","identity_unverified","unavailable"]);
  assert.equal(enriched[0].handoff_unix_ms, 900);
  assert.equal(enriched[3].step, null);
});
