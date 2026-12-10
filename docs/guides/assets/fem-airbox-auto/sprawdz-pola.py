from pathlib import Path
import hashlib, json, numpy as np
here=Path(__file__).parent
index=json.loads((here/'indeks-pol.json').read_text())
import tarfile
archive=tarfile.open(here/"20-pola-wezlowe-19-przebiegow.tar.gz","r:gz")
data={}
for member in archive:
    if member.isfile() and (member.name.endswith("accepted_observables_stream.v1.json") or "/accepted-observable-H_demag-" in member.name):
        data[member.name]=archive.extractfile(member).read()
archive.close()
def load(case,device):
    row,=[row for row in index[-6:] if row["script"]=="native/airbox_"+case+"_"+device+".py"]
    prefix=row["folder"]
    raw=json.loads(data[prefix+"accepted_observables_stream.v1.json"])
    cap=raw['capture']['carrier']
    field,=[f for f in raw['fields'] if f['metadata']['quantity_id']=='H_demag']
    assert cap["layout"]==field["metadata"]["layout"]
    assert field['metadata']['carrier_id']=='fem:local_nodes' and field['metadata']['n_comp']==3
    assert cap['source_clock']['accepted_step']==1
    assert cap['layout']['field_semantics']['descriptor']['function_space']['ordering']=='by_node'
    blob=data[prefix+field['file_name']]
    assert hashlib.sha256(blob).hexdigest()==field['values_sha256']
    h=np.frombuffer(blob,dtype="<f8").reshape(-1,3)
    assert len(h)==row["nodes"] and np.all(np.isfinite(h))
    return row,cap,h
results={}
for case in ('bilayer','curved_shells','perforated'):
    rc,cc,cpu=load(case,'cpu')
    rg,cg,gpu=load(case,'gpu')
    assert rc["topology"]==rg["topology"] and cc["source_clock"]==cg["source_clock"]
    assert cc["layout"]["field_semantics"]==cg["layout"]["field_semantics"]
    assert cc["fem_local_node_map"]==cg["fem_local_node_map"]
    mask=np.asarray(cc['layout']['field_semantics']['active_node_mask'],dtype=bool)
    delta=np.linalg.norm(cpu-gpu,axis=1)
    result={'run_ids':[rc['solver_run_id'],rg['solver_run_id']],'clock':cc["source_clock"],'topology':rc["topology"],'total_nodes':len(cpu),'magnetic_active_nodes':int(sum(mask)), 'max_abs_delta_all_nodes_Apm':float(np.max(delta)), 'max_abs_delta_active_nodes_Apm':float(np.max(delta[mask])), 'rms_delta_active_nodes_Apm':float(np.sqrt(np.mean(delta[mask]**2)))}
    print(case,len(cpu),int(sum(mask)),np.max(delta),np.max(delta[mask]),np.sqrt(np.mean(delta[mask]**2)))
    results[case]=result
expected=json.loads((here/"porownanie-pol.json").read_text())
for case,values in results.items():
    for key,value in values.items():
        if key.endswith("_Apm"):
            assert np.isclose(value,expected[case][key],rtol=1e-10,atol=0)
        else:
            assert value==expected[case][key]
print("Verified all three CPU/GPU pairs against the archived node fields.")
