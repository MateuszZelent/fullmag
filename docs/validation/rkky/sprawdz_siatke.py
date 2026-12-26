"""Reproduce the v3 topology check for the audited Fullmag revision. No LLG run."""
import json, sys, tempfile, math, os
from pathlib import Path
if len(sys.argv)!=2 or not __debug__:
    raise SystemExit("python sprawdz_siatke.py FULLMAG_ROOT (assertions enabled)")
folder=Path(__file__).resolve().parent
pkg=Path(sys.argv[1]).resolve()/"packages"/"fullmag-py"
if not (pkg/"src"/"fullmag"/"__init__.py").is_file():
    raise SystemExit("Fullmag checkout not found")
sys.dont_write_bytecode=True
sys.path[:0]=[str(pkg/"src"),str(pkg/"tests")]
os.environ["FULLMAG_FEM_MESH_CACHE_DIR"]=""
import fullmag as fm
from fullmag.meshing.persistence import load_mesh_artifact
from test_mtj_m21_public_script_e2e import _configure_coaxial_cone_study
import gmsh
expected=json.loads((folder/"fem_mesh_check.json").read_text(encoding="utf-8"))
fm.reset()
try:
    with tempfile.TemporaryDirectory() as tmp:
        path=Path(tmp)/"s.fullmag-mesh"
        st,_=_configure_coaxial_cone_study("audit_iec_mesh")
        saved=st.mesh.save_or_load(path)
        fm.reset()
        st,_=_configure_coaxial_cone_study("audit_iec_mesh")
        loaded=st.mesh.save_or_load(path)
        assert saved.action=="saved" and loaded.action=="loaded"
        assert saved.topology_fingerprint==loaded.topology_fingerprint
        c=load_mesh_artifact(path).mesh.mixed_layer_topology_certificate
        assert c.schema_version==expected["schema"] and c.certificate_status=="accepted"
        assert len(c.magnetic_regions)==3 and len(c.spacer_regions)==2
        assert c.nonconforming_face_count==c.orphan_face_count==c.nonmanifold_face_count==0
        print("Gmsh",gmsh.__version__)
        for old in expected["spacers"]:
            s=next(x for x in c.spacer_regions if x.spacer_id==old["spacer_id"])
            assert s.spacer_kind==old["spacer_kind"] and s.prism_element_count>0
            assert math.isclose(s.thickness_m,old["thickness_m"],rel_tol=1e-10)
            assert all(math.isclose(v,w,abs_tol=1e-18) for v,w in zip(s.z_bounds_m,old["z_bounds_m"]))
            m=c.interface_marker_by_name(s.interface_marker_name)
            assert m.pairing_kind=="matched_facet_pair" and m.facet_count>0
            print(s.spacer_id,s.spacer_kind,"d_nm",s.thickness_m*1e9,"prisms",s.prism_element_count,
                  "pairs",m.facet_count,"volume_m3",s.volume_m3,"area_m2",m.area_m2)
        print("PASS: certificate identity and topology. Compare counts and areas by Gmsh version.")
finally:
    fm.reset()
