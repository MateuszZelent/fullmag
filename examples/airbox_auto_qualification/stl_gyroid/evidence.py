"""Recheck slide metrics from the archived raw observations without rerunning meshing."""
import hashlib
import json
from math import isclose, isfinite
from pathlib import Path
from statistics import median
import sys

base = Path(__file__).resolve().parent


def read(name):
    return json.loads((base/name).read_text())


def passed_probe(row, reference, minimum):
    observed = (row["source"], row["start_m"], row["end_m"], row["target_element_size_m"])
    expected = (reference["source"], reference["start_m"], reference["end_m"], reference["target_m"])
    if observed != expected:
        raise ValueError(f"Observation does not match held-out probe {reference['source']}.")

    chord = row["maximum_chord_m"]
    normalized = chord / reference["target_m"]
    if not isfinite(normalized) or normalized <= 0. or not isclose(
        normalized, row["maximum_normalized_chord"], rel_tol=1e-12
    ):
        raise ValueError(f"Inconsistent maximum chord for held-out probe {row['source']}.")
    passed = row["distinct_tetrahedra"] >= minimum and normalized <= 1. + 1e-8
    if passed != row["pass"]:
        raise ValueError(f"Inconsistent pass flag for held-out probe {row['source']}.")
    return passed


def summarize(mode):
    d = read("gyroid-47."+mode+".checks.json")
    trial = read("summary.json")["gyroid-47."+mode]
    assert d["sha256"] == read("gyroid-47.topology.json")["sha256"]
    assert d["matched_interface"] == 110328 and d["connected_parts_including_air"] == 4
    assert d["max_rel_volume_error"] < 1e-8 and d["min_signed_volume_nm3"] > 0.
    held = [r for r in d["raw"] if r["series"] == "validation" and r["core"]]
    assert min(r["coverage_fraction"] for r in held) > 1.-1e-10
    validation = read("gyroid-47.validation.json")
    assert validation["sha256"] == d["sha256"]
    core = [
        row for row in validation["chords"]
        if max(map(abs, row["start_m"] + row["end_m"])) < 17e-9
    ]
    result = {"P2": trial["potential_p2"], "tets":d["tets"],"q_below_01":d["mean_ratio_below_01"]}
    for name, kind, minimum, expected_count in [
        ("wall", "ferromagnet", 3, 251),
        ("channel", "air_gap", 4, 93),
    ]:
        rows = [r for r in held if r["kind"] == kind]
        references = [row for row in core if row["medium"] == name]
        assert len(rows) == len(references) == expected_count
        pass_full = sum(passed_probe(row, reference, minimum)
                        for row, reference in zip(rows, references, strict=True))
        base_ok = [r["distinct_tetrahedra"] >= minimum and
                   r["maximum_chord_m"] <= r["feature_length_m"]/minimum*(1.+1e-8)
                   for r in rows]
        result[name] = dict(n=len(rows), pass_thickness=sum(base_ok), pass_full=pass_full,
                            median_max_nm=median(r["maximum_chord_m"] for r in rows)*1e9,
                            max_ratio=max(r["maximum_normalized_chord"] for r in rows))
    return result


if __name__ == "__main__":
    if sys.flags.optimize:
        sys.exit("Run the evidence check with Python assertions enabled.")
    for number in (23,35,47):
        path = base/f"gyroid-{number}.stl"
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        assert digest == read(path.stem+".topology.json")["sha256"]
        assert digest == read(path.stem+".probes.json")["sha256"]
    ref = read("reference.json")
    for n in ("35","47"):
        for series in ("measurements","validation"):
            for key in ("wall_all","channel_all"):
                assert ref[n][series][key]["wrong_samples"] == 0
    assert len(ref["23"]["invalid_input_tests"]) == 3
    assert sum(ref["23"]["measurements"][k]["wrong_segments"] for k in ("wall_all","channel_all")) == 8
    forbidden = {r["source"] for r in read("gyroid-47.validation.json")["chords"]}
    for name, expected in (("probes",491),("expanded",2455)):
        fit = read("gyroid-47."+name+".json")["chords"]
        assert not forbidden.intersection(r["source"] for r in fit)
        assert sum(r["resolution"]=="candidate" for r in fit)==expected
    outcome = {}
    for mode in ("volume-raw-selected","refined-raw-selected","expanded-raw-selected"):
        out = summarize(mode)
        outcome[mode] = out
        print(mode, out)
    assert [x["wall"]["pass_full"] for x in outcome.values()] == [109,181,212]
    assert [x["channel"]["pass_full"] for x in outcome.values()] == [91,93,93]
    assert outcome["expanded-raw-selected"]["wall"]["pass_thickness"] == 251
    assert outcome["expanded-raw-selected"]["P2"] == 1589821
    runs = read("gyroid-47.boundary.json")["runs"]
    assert len(runs)==2
    for r in runs:
        assert r["result"]["converged"]
        assert len(r["side_nm"]) == 3 and all(isclose(v, 120., abs_tol=1e-5) for v in r["side_nm"])
        assert [c["status"] for c in r["result"]["candidates"]] == ["tolerance_not_met"]*3+["passed"]
    print("PASS: source identities, held-out probes, face counts, volumes, slide metrics and both airbox estimates")
    (base/"evidence.json").write_text(json.dumps(outcome,indent=2)+"\n")
