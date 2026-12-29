"""Deterministic Stage 0 auto-seed script for fullmag-control-room-smoke (pr_gate).

Seeds a lightweight Permalloy waveguide scene in Fullmag Control Room via OpenAPI v2
`/v2/sessions/current/model/script/apply` so the 3D WebGL2 viewport, Explorer tree,
Command search palette, and five-engine GuardianSuite run against a live, non-empty model.
"""

from __future__ import annotations

import fullmag as fm

study = fm.study("control_room_smoke_waveguide")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")

study.universe(
    mode="manual",
    size=(1.2e-7, 4.0e-8, 5.0e-9),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.cell(1.0e-8, 1.0e-8, 5.0e-9)

waveguide = study.geometry(
    fm.Box(1.2e-7, 4.0e-8, 5.0e-9),
    name="Waveguide",
    object_id="waveguide",
)
waveguide.Ms = 800000.0
waveguide.Aex = 1.3e-11
waveguide.alpha = 0.02
waveguide.m = fm.texture.uniform(1.0, 0.0, 0.0)

study.exchange()
study.disable_demag()
study.solver(integrator="rk4", fix_dt=1.0e-14)
study.stages.add_relax(stage_id="initial_relax", tolT=1.0e-3, max_steps=20, solver="rk4", dt=1.0e-14)
