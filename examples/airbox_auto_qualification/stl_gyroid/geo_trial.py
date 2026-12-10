"""Probe Fullmag's separate shared-domain STL mesher on a declared finite box."""
import json, sys, time, traceback, resource
from pathlib import Path
import numpy as np
from surface import read_stl
from fullmag.meshing._gmsh_generators import generate_shared_domain_mesh_from_components
from fullmag.meshing._gmsh_types import AirboxOptions, ComponentDescriptor, MeshOptions
path=Path(__file__).parent/("gyroid-"+sys.argv[1]+".stl")
tri,sha=read_stl(path,1.0)
meta=json.loads(path.with_suffix(".topology.json").read_text())
assert meta["sha256"]==sha
case={"sha256":sha,"declared_box_nm":[64,64,64],"hmax_body_nm":4,"hmax_air_nm":8,
      "purpose":"separate Gmsh GEO pipeline, fixed diagnostic domain; no FEM solve"}
resource.setrlimit(resource.RLIMIT_CORE,(0,0))
t=time.monotonic()
try:
    comp=ComponentDescriptor("magnet",path,tuple(tri.min(axis=(0,1))),tuple(tri.max(axis=(0,1))))
    box=AirboxOptions(size=(64e-9,)*3,center=(0.,)*3,maximum_element_size=8e-9)
    result=generate_shared_domain_mesh_from_components([comp],hmax=4e-9,airbox=box,options=MeshOptions())
    mesh=result.mesh
    case.update(status="mesh_generated",nodes=len(mesh.nodes),cells=len(mesh.element_markers),markers=np.unique(mesh.element_markers).astype(int).tolist())
    np.savez_compressed(path.with_suffix(".pilot.npz"),nodes=mesh.nodes,markers=mesh.element_markers,types=mesh.cell_types,cells=mesh.cell_nodes,offsets=mesh.cell_offsets)
except Exception as error:
    case.update(status="rejected",error_type=type(error).__name__,message=str(error)[:750])
    traceback.print_exc()
finally:
    case["elapsed_s"]=time.monotonic()-t
    path.with_suffix(".geo.json").write_text(json.dumps(case,indent=2)+"\n")
    print(case,flush=True)
