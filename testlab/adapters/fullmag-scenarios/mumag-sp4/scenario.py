"""NIST muMAG Standard Problem #4 — 4-Lane Switching & S-State Parity (mumag-sp4).

Canonical Fullmag Python DSL translation via `fullmag.importers.mx3.valid_bridge` of `reference.mx3`:
- Thin film: 500 x 125 x 3 nm Permalloy (Ms = 800 kA/m, Aex = 13 pJ/m)
- Stage 1 (`stage_1_s_state`): zero-field relaxation from (1, 0.1, 0) to the equilibrium S-state
- Stage 2 (`stage_2_switch_h1`): switching dynamics under Field 1 mu0 H1 = (-24.6, +4.3, 0.0) mT, alpha = 0.02, 1 ns
- Validated across all 4 Fullmag lanes (fdm_cpu, fdm_gpu, fem_cpu, fem_gpu) + MuMax3 Oracle & NIST OOMMF reference.
"""

from __future__ import annotations

import math

import fullmag as fm

study = fm.study("mumag_sp4")
study.engine("fdm")
study.device("auto", precision="double")
study.mode("strict")

study.universe(
    mode="manual",
    size=(5.0e-7, 1.25e-7, 3.0e-9),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.cell(3.90625e-9, 3.90625e-9, 3.0e-9)

body = study.geometry(fm.Box(5.0e-7, 1.25e-7, 3.0e-9), name="body", object_id="body")
body.Ms = 800000.0
body.Aex = 1.3e-11
body.alpha = 0.0
body.m = fm.texture.uniform(1.0, 0.1, 0.0)

study.exchange()
study.demag()
study.solver(
    integrator="rk45",
    gamma=1.7595e11 * 4e-7 * math.pi,
    max_err=1.0e-5,
    dt_max=5.0e-13,
)

# Stage 1: Relax into equilibrium S-state at zero external field
study.stages.add_relax(
    stage_id="stage_1_s_state",
    tolT=1.0e-6,
    max_steps=100000,
    relax_alpha=1.0,
    max_err=1.0e-5,
    dt_min=1.0e-15,
    dt_max=5.0e-13,
)

# Stage 2: Apply NIST SP4 Field 1 (-24.6 mT, +4.3 mT, 0.0 mT) and evolve for 1 ns
body.alpha = 0.02


def _b_ext_mask(x: float, y: float, z: float, bx: float = -0.0246, by: float = 0.0043, bz: float = 0.0) -> tuple[float, float, float]:
    return (bx, by, bz)


_b_ext_ant = study.add_simpleantenna.arbitrary_mask(
    "global",
    shape=fm.Box(5.0e-7, 1.25e-7, 3.0e-9),
    time_origin="stage_local",
    id="b_ext",
    name="b_ext",
)
_b_ext_ant.add(fm.mask(_b_ext_mask, bx=-0.0246, by=0.0043, bz=0.0), name="uniform")
study.stages.add_field_drive(_b_ext_ant)
study.save("m", every=1.0e-11)
study.tableautosave(
    1.0e-12,
    quantities=["step", "t", "mx", "my", "mz", "e_total", "max_torque", "e_demag", "e_ex"],
)
study.stages.add_run(1.0e-9, stage_id="stage_2_switch_h1")
