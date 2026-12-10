"""Cross-check the candidate chords against known gyroid data, separate from fitting."""
import json
from pathlib import Path
import numpy as np
from probes import analyze
from surface import read_stl, verify


def reference(row):
    start, end = np.array([row["start_m"], row["end_m"]])*1e9
    points = start+np.arange(1, 10)[:, None]/10*(end-start)
    x, y, z = (points*(2*np.pi/40.)).T
    value = np.cos(x)*np.sin(y)+np.cos(y)*np.sin(z)+np.cos(z)*np.sin(x)
    return (np.abs(value) <= 0.4) == (row["medium"] == "wall")


def inside(row):
    return np.abs([row["start_m"], row["end_m"]]).max() < 17e-9


def check(rows):
    result = {}
    for medium in ("wall", "channel"):
        region = [r for r in rows if r["medium"] == medium and inside(r)]
        for mode in ("all", "candidate", "review"):
            group = [r for r in region if mode == "all" or r["resolution"] == mode]
            if not group:
                continue
            correct = np.stack([reference(r) for r in group])
            result[medium+"_"+mode] = dict(
                count=len(group), min_nm=min(r["width_m"] for r in group)*1e9,
                base_nm=float(np.median([r["base_m"] for r in group]))*1e9,
                target_nm=float(np.median([r["target_m"] for r in group]))*1e9,
                curvature=sum(r["base_m"] > r["target_m"] for r in group),
                wrong_segments=int(np.count_nonzero(~correct.all(axis=1))),
                wrong_centers=int(np.count_nonzero(~correct[:, 4])),
                wrong_samples=int(np.count_nonzero(~correct)))
    return result


def check_invalid(tri):
    reversed_face = tri.copy()
    reversed_face[0] = reversed_face[0, ::-1]
    examples = {"missing_face":tri[1:], "local_flip":reversed_face,
                "duplicate_face":np.concatenate([tri, tri[0:1]])}
    results = {}
    for name, invalid in examples.items():
        try:
            verify(invalid, "negative_fixture")
        except ValueError as exc:
            results[name] = str(exc)
        else:
            raise AssertionError(name+" unexpectedly accepted")
    return results


if __name__ == "__main__":
    root = Path(__file__).resolve().parent
    summary = {}
    for source in sorted(root.glob("gyroid-*.stl")):
        index = source.stem.split("-")[-1]
        tri, sha = read_stl(source, 1.)
        meta = json.loads(source.with_suffix(".topology.json").read_text())
        sample = json.loads(source.with_suffix(".probes.json").read_text())
        assert meta["sha256"] == sample["sha256"] == sha
        result = {"sha256":sha, "measurements":check(sample["chords"])}
        if index == "23":
            result["invalid_input_tests"] = check_invalid(tri)
        else:
            # Use a different stratification and discard every source face used to fit h.
            fit = {row["source"] for row in sample["chords"]}
            held = analyze(tri, meta, budget=517)
            rows = [r for r in held["chords"] if r["source"] not in fit]
            assert not fit.intersection(r["source"] for r in rows)
            heldout = dict(sha256=sha, unit_m=1., budget_per_medium=517, chords=rows)
            source.with_suffix(".validation.json").write_text(json.dumps(heldout,indent=2)+"\n")
            result["validation"] = check(rows)
        summary[index] = result
        print(index, json.dumps(result, ensure_ascii=False), flush=True)
    (root/"reference.json").write_text(json.dumps(summary, indent=2)+"\n")
