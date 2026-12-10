"""Compare the same material and channel points for larger concentric airboxes."""
from pathlib import Path
import json
import numpy as np
from airbox import GridReference, PanelSource, read_stl
from fullmag.meshing._airbox_extent import (
    _solve_harmonic, _interpolate_vector_field, _evaluate_roi_errors, _rms_vector,
)

ROOT = Path(__file__).resolve().parent
PREFIX = ROOT/"gyroid-47.stl"
SIDES = (80,120,160,200,240)


def load_case():
    tri, sha = read_stl(PREFIX, 1.)
    def load(suffix):
        obj = json.loads(PREFIX.with_suffix(suffix).read_text())
        assert obj["sha256"] == sha
        return obj
    source = PanelSource(tri, load(".topology.json"))
    choice = load(".boundary.json")
    roi = {k:np.asarray(v) for k,v in choice["roi_m"].items()}
    hold = load(".validation.json")["chords"]
    for medium in ("wall","channel"):
        segments = [r for r in hold if r["medium"]==medium and
                    np.abs([r["start_m"],r["end_m"]]).max() < 17e-9]
        roi["control_"+medium] = np.array([0.5*(np.array(r["start_m"])+r["end_m"]) for r in segments])
    return source, sha, roi


def main():
    source, sha, roi = load_case()
    ref = GridReference(source,1.25e-9)
    original = json.loads(PREFIX.with_suffix(".boundary.json").read_text())["runs"][-1]["result"]
    fields = {}
    for name, pts in roi.items():
        if name.startswith("control"):
            continue
        reference_rms = original["candidates"][-1]["roi_errors"][name]["reference_rms_Apm"]
        fields[name] = reference_rms
    data = dict(sha256=sha, condition="Robin", samples={k:len(v) for k,v in roi.items()}, candidates={})
    corrections = {}
    for side in SIDES:
        bounds = (np.full(3,-0.5*side*1e-9),np.full(3,0.5*side*1e-9))
        record = {"solver":{}, "roi":{}}
        values = {}
        for n in (23,46):
            counts = np.full(3,n,dtype=int)
            gradient, solver = _solve_harmonic(ref,bounds,counts,"robin",4./(side*1e-9))
            if not solver["converged"]:
                raise RuntimeError("Harmonic correction did not converge.")
            record["solver"][n] = solver
            values[n] = {k:-_interpolate_vector_field(gradient,bounds,counts,pts) for k,pts in roi.items()}
        corrections[side] = values[46]
        for name, fine in values[46].items():
            coarse = values[23][name]
            info = dict(correction_rms_Apm=_rms_vector(fine), discretization_rms_Apm=_rms_vector(fine-coarse),
                        max_Apm=float(np.linalg.norm(fine,axis=1).max()))
            info["estimated_Apm"] = info["correction_rms_Apm"]+info["discretization_rms_Apm"]
            if name in fields:
                info["limit_Apm"] = 900.+.012*fields[name]
                info["ratio"] = info["estimated_Apm"]/info["limit_Apm"]
            record["roi"][name] = info
        print(side,{k:round(v["estimated_Apm"],3) for k,v in record["roi"].items()},flush=True)
        data["candidates"][side] = record
    arrays = {}
    for side,item in data["candidates"].items():
        for name, row in item["roi"].items():
            field = corrections[side][name]
            arrays[name+"_"+str(side)] = field
            delta = field-corrections[120][name]
            row.update(delta_from_120_rms_Apm=_rms_vector(delta),
                       delta_from_120_max_Apm=float(np.linalg.norm(delta,axis=1).max()))
    np.savez_compressed(ROOT/"box-corrections.npz",**arrays)
    (ROOT/"larger.json").write_text(json.dumps(data,indent=2,allow_nan=False)+"\n")
    print("120 to 240",data["candidates"][240]["roi"],flush=True)


if __name__=="__main__":
    main()
