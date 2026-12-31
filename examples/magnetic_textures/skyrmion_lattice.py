"""2D periodic hexagonal skyrmion crystal with local pinning defect and drift.

Exercises Voronoi/Delaunay neighbor analysis under 2D PBC, hexatic order
parameter ``psi_6``, vacancy/5-7 defect formation near a localized anisotropy
defect, population drift removal, and collective phonon spectra.
"""

from __future__ import annotations

import math
import os

import fullmag as fm
from fullmag.model.texture_monitor import TextureMonitorConfig, TextureSupportSpec


LATTICE_CONSTANT_M = 80.0e-9
NX_CELLS = 6
NY_ROWS = 6
SIZE_X_M = NX_CELLS * LATTICE_CONSTANT_M
SIZE_Y_M = NY_ROWS * (0.5 * math.sqrt(3.0) * LATTICE_CONSTANT_M)
THICKNESS_M = 4.0e-9
CELL_M = (4.0e-9, SIZE_Y_M / round(SIZE_Y_M / 4.0e-9), 4.0e-9)
CURRENT_A_M2 = float(os.environ.get("FULLMAG_SKX_LATTICE_CURRENT_A_M2", "3.5e10"))
DRIFT_DURATION_S = float(os.environ.get("FULLMAG_SKX_LATTICE_DURATION_S", "4.0e-9"))
SAMPLE_PERIOD_S = float(os.environ.get("FULLMAG_SKX_LATTICE_SAMPLE_S", "25.0e-12"))

study = fm.study("magnetic_textures_skyrmion_lattice")
study.engine("fdm")
study.device(os.environ.get("FULLMAG_DEVICE", "auto"), precision="double")
study.mode("strict")
study.universe(
    mode="manual",
    size=(SIZE_X_M, SIZE_Y_M, THICKNESS_M),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.cell(*CELL_M)
study.pbc(x=True, y=True, z=False)
study.disable_demag()
study.b_ext(0.0, 0.0, 0.18)

crystal = study.geometry(
    fm.Box(size=(SIZE_X_M, SIZE_Y_M, THICKNESS_M), name="b20_plate_shape"),
    name="b20_plate",
    object_id="b20_plate",
)
crystal.Ms = 384.0e3
crystal.Aex = 3.25e-12
crystal.Dbulk = 0.583e-3
crystal.alpha = 0.04
crystal.m = fm.texture.skyrmion_lattice(
    lattice_constant=LATTICE_CONSTANT_M,
    radius=22.0e-9,
    wall_width=8.0e-9,
    lattice="hexagonal",
    kind="bloch",
    chirality=1,
    core_polarity=-1,
).with_mapping(space="world", projection="object_local")

defect = crystal.add_region(
    "pinning_defect",
    fm.Cylinder(radius=24.0e-9, height=THICKNESS_M, name="defect_cyl").translate(
        (0.0, 0.0, 0.0)
    ),
    region_id="pinning-defect",
    priority=10,
)
defect.material.Ku1 = 1.8e5
defect.material.anisU = (0.0, 0.0, 1.0)
defect.texture = fm.texture.uniform(0.0, 0.0, 1.0)

study.spin_torque(
    fm.ZhangLiSTT(
        current_density=(CURRENT_A_M2, 0.0, 0.0),
        degree=0.7,
        beta=0.12,
        id="lattice_drift_stt",
        target=fm.RegionRef("b20_plate"),
        lande_g=2.0,
        operator_version="zl_mumax3_central_v1",
    )
)
study.solver(
    integrator="rk45",
    dt_initial=1.0e-14,
    dt_min=1.0e-18,
    dt_max=5.0e-13,
    max_err=1.0e-5,
    gamma=221_100.0,
)
study.runtime_metadata(
    "magnetic_textures_lattice",
    {
        "expected_symmetry": "hexagonal",
        "lattice_constant_m": LATTICE_CONSTANT_M,
        "period_vectors_m": [[SIZE_X_M, 0.0], [0.0, SIZE_Y_M]],
        "periodic_axes": [True, True],
    },
)

# The monitor writes live tracks; saved magnetization remains available for replay.
study.monitors.add_textures(
    monitor_id="skyrmion_lattice-textures",
    name="skyrmion_lattice_textures",
    stage_id="drift_and_phonons",
    support=TextureSupportSpec(plane="xy", slice_mode="midplane", object_id="b20_plate"),
    every_s=SAMPLE_PERIOD_S,
    storage="tracks",
    config=TextureMonitorConfig(texture_family="lattice", max_cores=64),
    analysis_device="cpu",
)

study.stages.set_spin_torque_enabled(
    module_id="lattice_drift_stt", enabled=False, stage_id="disable_stt_relax"
)
study.stages.add_relax(
    stage_id="relax",
    algorithm="llg_overdamped",
    dt=2.0e-13,
    tolT=1.0e-5,
    max_steps=60_000,
)
study.stages.set_spin_torque_enabled(
    module_id="lattice_drift_stt", enabled=True, stage_id="enable_stt_drift"
)
study.stages.add_run(DRIFT_DURATION_S, stage_id="drift_and_phonons").autosave(
    fm.StageAutosave(
        target="main",
        format="zarr",
        layout="continuous",
        table=fm.TableAutosave(
            t_sampl=SAMPLE_PERIOD_S,
            quantities=("t", "mx", "my", "mz", "e_total"),
        ),
        fields=(fm.FieldAutosave("m", every=SAMPLE_PERIOD_S),),
    )
)
