"""Deterministic Stage 0 auto-seed script for control-room-workspace-e2e (release_gate).

Seeds a compact Permalloy FEM CPU waveguide study in Fullmag Control Room so the
end-to-end release gate exercises staged Inspector editing (with .fm-inspector DOM
root preservation and scene_revision advance), shared-domain FEM meshing, live solver
execution, 2D ECharts series rendering, and five-engine GuardianSuite full_matrix.
"""

from __future__ import annotations

import fullmag as fm

study = fm.study("control_room_workspace_e2e")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")

study.universe(
    mode="manual",
    size=(1.0e-7, 7.0e-8, 5.0e-8),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)

waveguide = study.geometry(
    fm.Box(6.0e-8, 3.0e-8, 1.0e-8),
    name="Waveguide",
    object_id="waveguide",
)
waveguide.Ms = 800000.0
waveguide.Aex = 1.3e-11
waveguide.alpha = 1.0
waveguide.m = fm.texture.uniform(1.0, 0.15, 0.0)
waveguide.mesh(minimum_element_size=5.0e-9, maximum_element_size=8.0e-9)

study.exchange()
study.disable_demag()
study.solver(integrator="rk4", fix_dt=2.0e-14)
study.tableautosave(
    every_steps=10,
    quantities=["step", "t", "mx", "my", "mz", "e_total", "e_ex"],
)
study.stages.add_relax(
    stage_id="waveguide_relax",
    tolT=1.0e-3,
    max_steps=40,
    relax_alpha=1.0,
    solver="rk4",
    dt=2.0e-14,
)
