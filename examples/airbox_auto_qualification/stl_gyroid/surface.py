"""Read binary STL triangles, verify every closed shell and retain their identity."""
import sys, hashlib, json
from pathlib import Path
import numpy as np
from scipy.sparse import coo_matrix
from scipy.sparse.csgraph import connected_components
from fullmag.meshing._stl_shells import ShellInput, classify_closed_shells

def read_stl(path, unit_m):
    raw=path.read_bytes()
    count=int.from_bytes(raw[80:84], "little")
    if len(raw)!=84+50*count or count==0 or not np.isfinite(unit_m) or unit_m<=0:
        raise ValueError("Provide a binary triangle STL and an explicit positive length scale.")
    dtype=[("normal","<f4",3),("tri","<f4",(3,3)),("attr","<u2")]
    tri=np.frombuffer(raw,dtype=dtype,offset=84)["tri"].astype(np.float64)*unit_m
    if not np.isfinite(tri).all():raise ValueError("Nonfinite vertex")
    return tri,hashlib.sha256(raw).hexdigest()

def surface_data(tri):
    points,faces=np.unique(tri.reshape(-1,3),axis=0,return_inverse=True)
    faces=faces.reshape(-1,3)
    directed=np.stack([faces,np.roll(faces,-1,axis=1)],axis=2).reshape(-1,2)
    edges,ids,counts=np.unique(np.sort(directed,axis=1),axis=0,return_inverse=True,return_counts=True)
    if np.any(counts!=2):raise ValueError("Every edge must have exactly two faces")
    pairs=np.argsort(ids).reshape(-1,2)//3
    adj=coo_matrix((np.ones(len(pairs)),pairs.T),shape=(len(faces),len(faces)))
    n,labels=connected_components(adj,directed=False)
    return points,faces,edges,n,labels

def verify(tri,digest):
    v,f,e,n,labels=surface_data(tri)
    shells=[ShellInput("magnet",(i+1,),tri[labels==i]) for i in range(n)]
    topology=classify_closed_shells(shells)
    rows=[]
    for i,shell in enumerate(shells):
        face_ids=f[labels==i]
        chi=len(np.unique(face_ids))-len(face_ids)//2
        if chi%2:raise ValueError("Invalid Euler number")
        rows.append(dict(component=i,triangles=len(face_ids),depth=topology.depths[i],
            euler=chi,genus=1-chi//2,signed_volume_m3=topology.signed_volumes[i]))
    return dict(sha256=digest,triangles=len(tri),vertices=len(v),euler=len(v)-len(e)+len(f),
                components=rows,unit_m=1.0,source="binary STL",status="closed_shells_verified")

if __name__=="__main__":
    here=Path(__file__).resolve().parent
    for path in sorted(here.glob("gyroid-*.stl")):
        print("Validate",path.name,flush=True)
        tri,digest=read_stl(path,unit_m=1.0)
        result=verify(tri,digest)
        print(result,flush=True)
        path.with_suffix(".topology.json").write_text(json.dumps(result,indent=2)+"\n")
