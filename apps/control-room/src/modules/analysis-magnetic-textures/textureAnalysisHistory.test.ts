import { describe, expect, it } from "vitest";
import { normalizeTextureResultManifestWire } from "@/kernel/api/ControlRoomApi";
import { safeTextureRecipeParameters, textureAnalysisRecipeRecord, readTextureAnalysisRecipes } from "./textureAnalysisHistory";
import { textureSourceProof } from "./textureSceneBinding";
import type { AnalysisSource } from "@/kernel/analysis";
import { createTextureReviewPersistence, textureReviewRecord } from "./textureReviewPersistence";
import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import { vi } from "vitest";

const source: AnalysisSource = {kind:"active-study", id:"active-study:session:scope=one:current",
  sessionId:"session",runId:"current",status:"partial",label:"Study"};
function wire(hash = "a".repeat(64), disc = "fdm") {
  return {result_id:"result",source:{source_kind:"active_session",source_id:"session:s:e1",
    stage_id:"stage",dataset_id:"monitor",portable_content_sha256:hash},support:{plane:"xy"},
    provenance:{requested_execution:{backend:"fdm",device:"cpu",precision:"f64",mode:"solve",lossy_fallback_used:false},
      resolved_execution:{backend:"fdm",device:"cpu",precision:"f64",mode:"solve",lossy_fallback_used:false},
      resolved_analysis_device:"cpu",discretization:disc,field_revision:"2",mesh_revision:null}};
}
describe("source-bound texture recipes", () => {
  it("binds the selected session with the same execution evidence as the browser review", () => {
    const lane = {backend:"fdm",device:"cpu",precision:"f64",mode:"native",lossy_fallback_used:false};
    const input = wire();
    const manifest = normalizeTextureResultManifestWire({...input,
      source:{...input.source, stage_id:null, dataset_id:null},
      provenance:{...input.provenance, requested_execution:lane, resolved_execution:lane,
        requested_analysis_device:"cpu", resolved_analysis_device:"cpu"}});
    expect(textureSourceProof(manifest)).toMatchObject({
      scopeSha256:"86709cbad3aeabc9aba5821d1f3e6a1757dc66f35e692d35171dc2d4fc9092ca",
      execution:"18d4ae02a8b54476f7989c4489d07bc678070689854ecc51a1a62cea6c671fc9",
    });
  });

  it("propagates the physical fingerprint and accepts FDM without a mesh revision", () => {
    const manifest = normalizeTextureResultManifestWire(wire());
    expect(manifest.provenance.mesh_revision).toBeNull();
    expect(textureSourceProof(manifest)).toMatchObject({kind:"active_session",sha256:"a".repeat(64),discretization:"fdm"});
    expect(textureSourceProof(normalizeTextureResultManifestWire(wire("not-a-hash")))).toBeNull();
    expect(textureSourceProof(normalizeTextureResultManifestWire(wire("a".repeat(64),"fem_tet4_p1"))))
      .toMatchObject({discretization:"fem"});
    expect(textureSourceProof(normalizeTextureResultManifestWire(wire("a".repeat(64),"fem_p1"))))
      .toMatchObject({discretization:"fem"});
  });
  it("pins scene writes to the original session scope and rejects unscoped sources", async () => {
    const list = vi.fn(async () => ({scene_revision:1,definitions:[]}));
    const create = vi.fn(async (request: {definition:unknown}) => ({definition:request.definition}));
    const api = {analysis:{postprocessing:{definitions:{list,create,patch:vi.fn(),remove:vi.fn()}}}} as unknown as ControlRoomApi;
    const scoped: AnalysisSource = {...source,id:"active-study:session:scope=session%3A1:current"};
    const adapter = createTextureReviewPersistence(api, scoped)!;
    await adapter.listRecords(scoped);
    expect(list).toHaveBeenCalledWith(expect.objectContaining({sessionScopeKey:"session:1"}));
    expect(createTextureReviewPersistence(api, {...source,id:"active-study:session:current"})).toBeNull();
    expect(() => textureReviewRecord(scoped, {baseRevision:"r",phasorConvention:"exp_plus_i_omega_t",
      sceneBinding:{digest:"c".repeat(64),tracks:{},events:{},sourceProof:textureSourceProof(normalizeTextureResultManifestWire(wire()))!},
      baseParameters:{object_id:"/private/path"},corrections:[],eventIds:[],selectedTrackIds:[],
      focusedTrackId:null,frameIndex:0,followMode:"inspect_frame"})).toThrow("cannot be saved");
  });
  it("round trips only bounded, non-path parameters and never stores source paths", () => {
    const proof = textureSourceProof(normalizeTextureResultManifestWire(wire()))!;
    const record = textureAnalysisRecipeRecord(source,"result","track",{object_id:"film"},
      "exp_plus_i_omega_t",proof,null)!;
    expect(readTextureAnalysisRecipes([record])).toHaveLength(1);
    expect(JSON.stringify(record)).not.toContain(source.id);
    expect(safeTextureRecipeParameters({reference_source:{path:"/private/run.zarr"}})).toBeNull();
    expect(safeTextureRecipeParameters({object_id:"/private/file"})).toBeNull();
    expect(safeTextureRecipeParameters({signal:Array(1000).fill(1)})).toBeNull();
    expect(safeTextureRecipeParameters({waveguide:{width_m:Infinity}})).toBeNull();
    const altered = {...record,payload:{...record.payload,recipe:{...(record.payload.recipe as object),
      sourceProof:{...proof,sha256:"b".repeat(64)}}}};
    expect(readTextureAnalysisRecipes([altered])).toEqual([]);
  });
});
