# %% Spatial Ru thickness map in a symmetric Py/Ru/Py stack.
# Open this file in Fullmag or run it from a complete checkout.
# Data and uncertainty definitions: docs/validation/rkky/README.md
from pathlib import Path
import json

import fullmag as fm

source = Path(__file__).resolve().parents[1] / "docs" / "validation" / "rkky" / "ru-py-2007.json"
law = json.loads(source.read_text(encoding="utf-8"))
d = 1.0e-9  # Physical reference gap. The map only affects IEC.
t = 30e-9
w = 20e-9
# Node values in metres, rows along Y and columns along X in world coordinates.
ru_map = {
    "version": "ru_thickness_map.v1",
    "interpolation": "bilinear",
    "x_m": [-w / 2, 0.0, w / 2],
    "y_m": [-w / 2, w / 2],
    "values_m": [[0.52e-9, 0.84e-9, 1.18e-9], [0.64e-9, 0.96e-9, 1.30e-9]],
}

study = fm.study("py_ru_map_dynamics")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.cell(w / 4, w / 4, t)

# %% Two 4 × 4 films without demagnetization to isolate interlayer exchange.
bottom = study.geometry(
    fm.Box(w, w, t).translate((0, 0, t / 2)), name="bottom_fm", object_id="bottom_fm",
)
top = study.geometry(
    fm.Box(w, w, t).translate((0, 0, 1.5 * t + d)), name="top_fm", object_id="top_fm",
)
for layer in (bottom, top):
    layer.Ms = 8e5
    layer.Aex = 1.3e-11
    layer.alpha = 0.1
bottom.m = fm.init.UniformMagnetization((0.8, 0.6, 0.0))
top.m = fm.init.UniformMagnetization((0.8, -0.6, 0.0))
study.geometry_object(
    fm.Box(w, w, d).translate((0, 0, t + d / 2)),
    name="Ru", type="conductor", object_id="ru", geometry_name="ru_volume",
)

# %% Sample local thickness first, then evaluate the signed J1 and J2 table.
study.exchange()
study.disable_demag()
study.couplings.interlayer_exchange(
    bottom, top, surface_selector="auto_facing", coupling_id="iec_ru",
    spacer="ru", spacer_material="Ru", spacer_thickness_m=d, law=law,
    spacer_thickness_map=ru_map,
)
study.solver(gamma=2.211e5, integrator="rk4", fix_dt=1e-14)
study.stages.add_run(until=1e-11)
