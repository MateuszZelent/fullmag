"""Run with the path to the specified Fullmag checkout. No native solver run."""
import json, sys, runpy
from pathlib import Path
if len(sys.argv)!=2 or not __debug__:
    raise SystemExit("python sprawdz_deklaracje.py FULLMAG_ROOT (assertions enabled)")
folder=Path(__file__).resolve().parent
src=Path(sys.argv[1]).resolve()/"packages"/"fullmag-py"/"src"
if not (src/"fullmag"/"__init__.py").is_file():
    raise SystemExit("Fullmag checkout not found")
sys.dont_write_bytecode=True
sys.path.insert(0,str(src))
import fullmag as fm
from fullmag.world import begin_script_capture, capture_declared_stages, finish_script_capture
expected=json.loads((folder/"problem_iec.json").read_text(encoding="utf-8"))
fm.reset()
begin_script_capture()
try:
    runpy.run_path(str(folder/"study_iec.py"))
    stages=capture_declared_stages()
    assert len(stages)==1
    ir=stages[0].problem.to_ir(include_geometry_assets=False)
    for k in ("ir_version","mtj_schema_version","couplings","geometry","magnets","materials",
              "energy_terms","study","backend_policy","validation_profile"):
        assert expected[k]==ir[k], "IR mismatch: "+k
    assert (expected["problem_meta"]["runtime_metadata"]["runtime_selection"]==
            ir["problem_meta"]["runtime_metadata"]["runtime_selection"])
    print("PASS: Python -> ProblemIR. No native solver run.")
finally:
    finish_script_capture()
    fm.reset()
