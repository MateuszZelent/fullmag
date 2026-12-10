"""Extend the sizing set, keeping all evaluation start faces out of the fit."""
import json
from pathlib import Path
from probes import analyze
from surface import read_stl

path = Path(__file__).resolve().parent/"gyroid-47.stl"
tri, sha = read_stl(path, 1.)
topology = json.loads(path.with_suffix(".topology.json").read_text())
fit = json.loads(path.with_suffix(".probes.json").read_text())
control = json.loads(path.with_suffix(".validation.json").read_text())
assert topology["sha256"] == fit["sha256"] == control["sha256"] == sha
reserved = {r["source"] for r in control["chords"]}
base = {r["source"] for r in fit["chords"]}
assert not reserved.intersection(base)
extra = analyze(tri, topology, 1536)
new = [r for r in extra["chords"] if r["source"] not in reserved | base]
rows = fit["chords"] + new
assert not reserved.intersection(r["source"] for r in rows)
print("Original accepted probes:",len(fit["chords"]),"extra:",len(new),
      "usable:",sum(r["resolution"] == "candidate" for r in rows))
out = dict(sha256=sha, unit_m=1., original_budget=384, extra_budget=1536,
           additional_rejections=extra["rejections"], chords=rows)
path.with_suffix(".expanded.json").write_text(json.dumps(out,indent=2)+"\n")
