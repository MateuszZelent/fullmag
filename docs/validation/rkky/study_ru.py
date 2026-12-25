# %% Example of loading one Ru calibration in SI. Use the adjacent JSON file.
from pathlib import Path
from math import pi
import json

import fullmag as fm

table = json.loads(Path(__file__).with_name("ru-py-2007.json").read_text(encoding="utf-8"))
d = 0.49e-9
t = 30e-9
w = 10e-9
study = fm.study("ru_iec_remanence")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.cell(w, w, t)

# %% Symmetric two-macrospin check. No demagnetization or anisotropy.
lo = study.geometry(fm.Box(w, w, t).translate((0, 0, t / 2)), name="bottom_fm")
hi = study.geometry(fm.Box(w, w, t).translate((0, 0, 1.5 * t + d)), name="top_fm")
for layer, y in ((lo, 0.6), (hi, -0.6)):
    layer.Ms = 8e5
    layer.Aex = 1.3e-11
    layer.alpha = 0.1
    layer.m = fm.init.UniformMagnetization((0.8, y, 0.0))

study.geometry_object(
    fm.Box(w, w, d).translate((0, 0, t + d / 2)), name="Ru", type="conductor",
    object_id="ru", geometry_name="ru_volume",
)
study.exchange()
study.disable_demag()
study.couplings.interlayer_exchange(
    lo, hi, surface_selector="auto_facing", coupling_id="iec_ru",
    spacer="ru", spacer_material="Ru", spacer_thickness_m=d, law=table,
)
# The public tolT parameter is in teslas. The reference threshold is 0.1 A/m.
study.stages.add_relax(algorithm="projected_gradient_bb", max_steps=2000, tolT=4e-7 * pi * 0.1)
