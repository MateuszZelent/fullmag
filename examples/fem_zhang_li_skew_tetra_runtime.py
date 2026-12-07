"""Named native FEM Zhang-Li CPU/GPU time-domain workload.

This is intentionally a public Study/runner workload, not a native test
binary. It uses the checked-in skew tetra mesh, sampled nonuniform initial
magnetization, fixed-step Heun integration, and exactly ten LLG steps.
"""

from __future__ import annotations

import json
import os
from pathlib import Path

import fullmag as fm


ASSET_DIR = Path(__file__).with_name("assets")
REFINEMENT = int(os.environ.get("FULLMAG_ZHANG_LI_REFINEMENT", "0"))
MESH_PATH = ASSET_DIR / f"zhang_li_skew_tetra_r{REFINEMENT}.mesh.json"
STEPS = int(os.environ.get("FULLMAG_ZHANG_LI_STEPS", "10"))
# A binary-exact default makes ten fixed steps terminate exactly at `until`,
# avoiding a roundoff-only partial final step in the public time loop.
DT_S = float(os.environ.get("FULLMAG_ZHANG_LI_DT_S", repr(2.0**-50)))
CURRENT_SIGN = float(os.environ.get("FULLMAG_ZHANG_LI_CURRENT_SIGN", "1"))
DEFAULT_UNTIL = STEPS * DT_S
DEVICE = os.environ.get("FULLMAG_ZHANG_LI_DEVICE", "").strip().lower()


def sampled_magnetization() -> fm.init.SampledMagnetization:
    """Sample one smooth physical initial state at every P1 mesh node."""
    nodes = json.loads(MESH_PATH.read_text(encoding="utf-8"))["nodes"]
    return fm.init.SampledMagnetization(
        [(1.0 + x / 20e-9, y / 10e-9, 0.2 + z / 10e-9) for x, y, z in nodes]
    )


study = fm.study("fem_zhang_li_skew_tetra_runtime")
study.engine("fem")
if DEVICE:
    study.device(DEVICE, precision="double")
study.mode("strict")
study.interactive(False)

body = study.geometry(fm.Box(size=(20e-9, 10e-9, 10e-9), name="body"), name="body")
body.Ms = 800e3
body.Aex = 13e-12
body.alpha = 0.02
# Sampling the same smooth state at each refinement preserves the public
# P1 authoring path while making spatial convergence meaningful.
body.m = sampled_magnetization()
study.objects.mesh.defaults(order=1, maximum_element_size=20e-9, source=str(MESH_PATH))

study.exchange()
study.disable_demag()
study.spin_torque(
    fm.ZhangLiSTT(
        current_density=(CURRENT_SIGN * 8.0e12, 0.0, 0.0),
        degree=0.55,
        beta=0.08,
        id="zhang_li_skew_tetra",
        target=fm.RegionRef("body"),
        lande_g=2.0,
        operator_version="zl_central_reference_v1",
    )
)
study.solver(integrator="heun", fix_dt=DT_S)
study.save("m", every=DT_S)
study.save("E_total", every=DT_S)
study.run(DEFAULT_UNTIL)
