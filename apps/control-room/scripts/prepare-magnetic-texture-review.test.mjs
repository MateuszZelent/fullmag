import test from "node:test";
import assert from "node:assert/strict";
import {localFrame, parseOptions, checkOwner, checkJob, checkDefinition, proofFromManifest} from "./prepare-magnetic-texture-review.mjs";

const argv = ["--origin","http://127.0.0.1:3197","--session-id","slot-1",
  "--scope","session=slot-1&epoch=slot-1%401&request_scope_epoch=instance%3A1",
  "--run-id","run-1","--object-id","nanotrack","--baseline-session-id","original",
  "--confirm-write-to-slot","slot-1"];
const options = parseOptions(argv);
const rows = [{session_id:"original",current:true},{session_id:"slot-1",current:false,
  session_scope:options.scope,name:"Magnetic texture verification " + "a".repeat(32)}];
const status = {session:{session_id:"slot-1",session_epoch:"slot-1@1",request_scope_epoch:"instance:1"},
  lifecycle:{session_resource:"active"}};
const run = {session_id:"slot-1",run_id:"run-1",status:"completed"};
const schemas = ["analysis.magnetic-textures.analysis-recipe.v1",
  "analysis.magnetic-textures.track-corrections.v1","analysis.magnetic-textures.workspace-settings.v1"];
const proof = {kind:"active_session",sha256:"a".repeat(64),scopeSha256:"b".repeat(64),
  discretization:"fdm",execution:"c".repeat(64)};

test("guard diagnostics identify the failed check without leaking request content", () => {
  const err = {stack:`Error: private payload
    at fail (file:///opt/prepare-magnetic-texture-review.mjs:20:35)
    at requireValue (file:///opt/prepare-magnetic-texture-review.mjs:21:62)
    at checkJob (file:///opt/prepare-magnetic-texture-review.mjs:66:3)`};
  assert.equal(localFrame(err),"66");
  assert.equal(localFrame({stack:"Error: private payload"}),"unknown");
});

test("requires explicit distinct slot and canonical scope", () => {
  assert.equal(options.sessionId,"slot-1");
  for (const [index,value] of [[1,"http://example.org"],[3,"original"],[5,"session=other&epoch=a&request_scope_epoch=b"],
    [11,"slot-1"],[13,"original"]]) {
    const changed = [...argv]; changed[index] = value;
    assert.throws(() => parseOptions(changed));
  }
  assert.throws(() => parseOptions([...argv,"--session-id","slot-1"]));
});
test("rejects foreign, inactive, unnamed and changed runs", () => {
  checkOwner(options,rows,status,run);
  assert.throws(() => checkOwner(options,rows,{...status,session:{...status.session,request_scope_epoch:"new"}},run));
  assert.throws(() => checkOwner(options,rows,status,{...run,run_id:"other"}));
  assert.throws(() => checkOwner(options,[rows[0],{...rows[1],name:"User project"}],status,run));
  assert.throws(() => checkOwner(options,[{...rows[0],current:false},rows[1]],status,run));
});
test("allows only the specified active snapshot track job", () => {
  const job = {operation:"track",source:{kind:"active_session"},object_id:"nanotrack",parameters:{object_id:"nanotrack"},analysis_device:"cpu"};
  const path = "/v2/analysis/textures/jobs";
  checkJob(options,path,job);
  for (const changed of [{...job,operation:"lattice"},{...job,object_id:"other"},
    {...job,source:{kind:"artifact_path",path:"/tmp/a"}},{...job,reference_source:{kind:"saved_run"}},
    {...job,parameters:{object_id:"other"}},{...job,parameters:{overrides:[]}},
    {...job,source:{kind:"active_session",path:"/other"}},{...job,analysis_device:"gpu"}]) {
    assert.throws(() => checkJob(options,path,changed));
  }
  assert.throws(() => checkJob(options,"/v2/other",job));
});
test("requires measured recipe and a single bound track", () => {
  const def = (schema,settings) => ({expected_scene_revision:3,definition:{definition_id:"id",
    module_id:"analysis.magnetic-textures",definition_schema:schema,settings}});
  const recipe = def(schemas[0],{recipe:{resultId:"result-1",operation:"track",sourceProof:proof}});
  assert.equal(checkDefinition(recipe,schemas,"result-1",proof),schemas[0]);
  assert.throws(() => checkDefinition(recipe,schemas,"foreign",proof));
  const review = def(schemas[1],{selectedTrackIds:["t1"],sceneBinding:{digest:"d".repeat(64),
    tracks:{t1:"e".repeat(64)},sourceProof:proof}});
  assert.equal(checkDefinition(review,schemas,"result-1",proof),schemas[1]);
  assert.throws(() => checkDefinition({...review,definition:{...review.definition,
    settings:{...review.definition.settings,selectedTrackIds:["t1","t2"]}}},schemas,"result-1",proof));
  assert.throws(() => checkDefinition(review,schemas,"result-1",{...proof,execution:"0".repeat(64)}));
});

test("reconstructs the exact qualified proof from the wire manifest", () => {
  const lane = {backend:"fdm",device:"cpu",precision:"f64",mode:"native",lossy_fallback_used:false};
  const manifest = {source:{source_kind:"active_session",portable_content_sha256:"a".repeat(64),
    stage_id:null,dataset_id:null},provenance:{discretization:"fdm",requested_execution:lane,
    resolved_execution:lane,requested_analysis_device:"cpu",resolved_analysis_device:"cpu"}};
  const p = proofFromManifest(manifest);
  assert.equal(p.sha256,"a".repeat(64));
  assert.equal(p.discretization,"fdm");
  // Same active-session example as textureAnalysisHistory.test.ts.
  assert.equal(p.scopeSha256,"86709cbad3aeabc9aba5821d1f3e6a1757dc66f35e692d35171dc2d4fc9092ca");
  assert.equal(p.execution,"18d4ae02a8b54476f7989c4489d07bc678070689854ecc51a1a62cea6c671fc9");
  assert.equal(proofFromManifest({...manifest,source:{...manifest.source,source_kind:"saved_run"}}),null);
  assert.equal(proofFromManifest({...manifest,provenance:{...manifest.provenance,
    resolved_execution:{...lane,device:"unknown"}}}),null);
  const recipe = {expected_scene_revision:0,definition:{definition_id:"id",module_id:"analysis.magnetic-textures",
    definition_schema:schemas[0],settings:{recipe:{resultId:"result-1",operation:"track",sourceProof:p}}}};
  checkDefinition(recipe,schemas,"result-1",p);
  assert.throws(() => checkDefinition(recipe,schemas,"result-1",{...p,execution:"0".repeat(64)}));
});
