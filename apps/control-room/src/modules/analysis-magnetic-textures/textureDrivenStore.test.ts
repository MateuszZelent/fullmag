import { describe, expect, it } from "vitest";
import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import { normalizeTextureResultManifestWire } from "@/kernel/api/ControlRoomApi";
import { MagneticTexturesModuleStore } from "./magneticTexturesStore";

const TEST_SCOPE = "session=r&epoch=r%401&request_scope_epoch=api%3A1";

describe("driven-only results", () => {
  it("preserves previously measured modes and unrelated evidence", async () => {
    const store = new MagneticTexturesModuleStore();
    let sequence = 0;
    const manifests = new Map<string, ReturnType<typeof normalizeTextureResultManifestWire>>();
    const api = {getSessionScopeKey:()=>TEST_SCOPE,analysis:{textures:{
      submitJob:async (request:{operation:string; parameters:Record<string,unknown>}) => {
        const id = "r" + ++sequence;
        const mode = request.parameters.modes ? {
          schema_version:"topological_modes.v1",phasor_convention:"exp_plus_i_omega_t",
          texture_invariants:{trust:"diagnostic",texture_class:"Uniform / Unresolved"},
          modes:[{mode_id:"mode-1",frequency_hz:1e9,n_r:0,m:1,rotary_sense:"ccw",
            purity:1,rotary_asymmetry:1,classification_confidence:1,classification_status:"classified",
            core_localization_eta:1,top_harmonics:[],radial_nodes_m:[]}],doublets:[],
        } : null;
        const summary = request.parameters.driven_response ? {circular_dichroism:{
          frequencies_hz:[1e9],chi_plus_imag_loss:[1],chi_minus_imag_loss:[2],d_cd:[1/3]}} :
          request.parameters.driven_frc ? {driven_frc:{frequencies_hz:[1,2,3,4,5],power_p:[1,2,3,4,5]}} : {};
        manifests.set(id, normalizeTextureResultManifestWire({result_id:id,mode_classification:mode,
          summary,blocks:[],warnings:[],provenance:{},completeness:{is_complete:true}}));
        return {job_id:id,result_id:id,status:"completed",operation:request.operation};
      },
      result:async (id:string) => manifests.get(id),
      tracks:async (id:string) => ({result_id:id,items:[],tracks:[],next_cursor:null}),
      events:async (id:string) => ({result_id:id,items:[],next_cursor:null}),
    }}} as unknown as ControlRoomApi;
    store.syncSourceOwner({kind:"saved-run",id:"saved:a",runId:"a",label:"A"});
    await store.runAnalysis(api,"classify_modes",{modes:[]});
    const old = store.getSnapshot().classifiedModes;
    expect(old[0]?.modeId).toBe("mode-1");
    const prior = {resultId:"prior",summary:{},blocks:[],unavailable:[]};
    store.patchState({hasSavedFieldFrames:true,measurementResults:{branches:prior,bicoherence:prior}});
    await store.runAnalysis(api,"classify_modes",{driven_response:{frequencies_hz:[1e9]}});
    expect(store.getSnapshot().classifiedModes).toBe(old);
    expect(store.getSnapshot().hasSavedFieldFrames).toBe(true);
    expect(store.getSnapshot().measurementResults.branches).toBe(prior);
    expect(store.getSnapshot().spectroscopy.circularDichroism).toEqual([1/3]);
    await store.runAnalysis(api,"bicoherence_3ms",{compute_bicoherence:false,driven_frc:{}});
    expect(store.getSnapshot().measurementResults.bicoherence).toBe(prior);
    expect(store.getSnapshot().spectroscopy.circularDichroism).toEqual([1/3]);
  });
  it("rejects a mismatched physical support before applying any result", async () => {
    const store = new MagneticTexturesModuleStore();
    const api = {getSessionScopeKey:()=>TEST_SCOPE,analysis:{textures:{
      submitJob:async () => ({job_id:"j",result_id:"r",status:"completed",operation:"classify_modes"}),
      result:async () => normalizeTextureResultManifestWire({result_id:"r",blocks:[],warnings:[],
        summary:{circular_dichroism:{frequencies_hz:[1e9],d_cd:[0.5]}},provenance:{}}),
    }}} as unknown as ControlRoomApi;
    store.syncSourceOwner({kind:"saved-run",id:"saved:a",runId:"a",label:"A"});
    await expect(store.runAnalysis(api,"classify_modes",{},undefined,undefined,{validateManifest:()=>false}))
      .rejects.toThrow("physical support");
    expect(store.getResultId()).toBeNull();
    expect(store.getSnapshot().reportResults).toEqual([]);
    expect(store.getSnapshot().spectroscopy.circularDichroism).toEqual([]);
  });
});
