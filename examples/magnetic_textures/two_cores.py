"""Opposing-motion two-core skyrmion benchmark for multi-object tracking.

Initializes two well-separated Neel skyrmions of opposite core polarity inside
a shared chiral nanotrack and drives them with opposite localized field/current
response so their trajectories move at distinct velocities while single-moment
global tracking would collapse to the midpoint.
"""

from __future__ import annotations

import os

import fullmag as fm
from fullmag.model.texture_monitor import TextureMonitorConfig, TextureSupportSpec


LENGTH_M = 400.0e-9
WIDTH_M = 120.0e-9
THICKNESS_M = 2.0e-9
CELL_M = (2.0e-9, 2.0e-9, 2.0e-9)
CURRENT_DENSITY_A_M2 = float(os.environ.get("FULLMAG_TWO_CORES_CURRENT_A_M2", "6.0e10"))
RUN_DURATION_S = float(os.environ.get("FULLMAG_TWO_CORES_DURATION_S", "3.0e-9"))
SAMPLE_PERIOD_S = float(os.environ.get("FULLMAG_TWO_CORES_SAMPLE_S", "50.0e-12"))

study = fm.study("magnetic_textures_two_cores")
study.engine("fdm")
study.device(os.environ.get("FULLMAG_DEVICE", "auto"), precision="double")
study.mode("strict")
study.universe(
    mode="manual",
    size=(LENGTH_M, WIDTH_M, THICKNESS_M),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.cell(*CELL_M)
study.demag()

track = study.geometry(
    fm.Box(size=(LENGTH_M, WIDTH_M, THICKNESS_M), name="nanotrack_shape"),
    name="nanotrack",
    object_id="nanotrack",
)
track.Ms = 580.0e3
track.Aex = 15.0e-12
track.alpha = 0.10
track.Ku1 = 0.80e6
track.anisU = (0.0, 0.0, 1.0)
track.Dind = 3.0e-3
track.m = fm.texture.uniform(0.0, 0.0, 1.0)

left_seed = track.add_region(
    "left_core_seed",
    fm.Cylinder(radius=45.0e-9, height=THICKNESS_M, name="left_seed_cyl").translate(
        (-100.0e-9, 0.0, 0.0)
    ),
    region_id="left-core-seed",
    priority=10,
)
left_seed.texture = (
    fm.texture.neel_skyrmion(
        radius=20.0e-9,
        wall_width=6.0e-9,
        chirality=1,
        core_polarity=-1,
    )
    .with_mapping(space="world", projection="object_local")
    .translate(-100.0e-9, 0.0, 0.0)
)

right_seed = track.add_region(
    "right_core_seed",
    fm.Cylinder(radius=45.0e-9, height=THICKNESS_M, name="right_seed_cyl").translate(
        (100.0e-9, 0.0, 0.0)
    ),
    region_id="right-core-seed",
    priority=11,
)
right_seed.texture = (
    fm.texture.neel_skyrmion(
        radius=20.0e-9,
        wall_width=6.0e-9,
        chirality=1,
        core_polarity=-1,
    )
    .with_mapping(space="world", projection="object_local")
    .translate(100.0e-9, 0.0, 0.0)
)

left_drive_half = track.add_region(
    "left_drive_half",
    fm.Box(size=(0.5 * LENGTH_M, WIDTH_M, THICKNESS_M), name="left_half_box").translate(
        (-0.25 * LENGTH_M, 0.0, 0.0)
    ),
    region_id="left-drive-half",
    priority=1,
)
right_drive_half = track.add_region(
    "right_drive_half",
    fm.Box(size=(0.5 * LENGTH_M, WIDTH_M, THICKNESS_M), name="right_half_box").translate(
        (0.25 * LENGTH_M, 0.0, 0.0)
    ),
    region_id="right-drive-half",
    priority=2,
)

study.spin_torque(
    fm.ZhangLiSTT(
        current_density=(-CURRENT_DENSITY_A_M2, 0.0, 0.0),
        degree=0.7,
        beta=0.10,
        id="stt_left_inward",
        target=fm.RegionRef("nanotrack", "left-drive-half"),
        lande_g=2.0,
        operator_version="zl_mumax3_central_v1",
    )
)
study.spin_torque(
    fm.ZhangLiSTT(
        current_density=(CURRENT_DENSITY_A_M2, 0.0, 0.0),
        degree=0.7,
        beta=0.10,
        id="stt_right_inward",
        target=fm.RegionRef("nanotrack", "right-drive-half"),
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
    "magnetic_textures_benchmark",
    {
        "scenario": "two_cores",
        "expected_core_count": 2,
        "opposing_drive_current_A_m2": CURRENT_DENSITY_A_M2,
    },
)

# The monitor writes live tracks; saved magnetization remains available for replay.
study.monitors.add_textures(
    monitor_id="two_cores-textures",
    name="two_cores_textures",
    stage_id="drive_opposing",
    support=TextureSupportSpec(plane="xy", slice_mode="midplane", object_id="nanotrack"),
    every_s=SAMPLE_PERIOD_S,
    storage="tracks",
    config=TextureMonitorConfig(texture_family="skyrmion", max_cores=2),
    analysis_device="cpu",
)

study.stages.set_spin_torque_enabled(
    module_id="stt_left_inward", enabled=False, stage_id="disable_left_stt"
)
study.stages.set_spin_torque_enabled(
    module_id="stt_right_inward", enabled=False, stage_id="disable_right_stt"
)
study.stages.add_relax(
    stage_id="relax",
    algorithm="llg_overdamped",
    dt=2.0e-13,
    tolT=1.0e-5,
    max_steps=40_000,
)
study.stages.set_spin_torque_enabled(
    module_id="stt_left_inward", enabled=True, stage_id="enable_left_stt"
)
study.stages.set_spin_torque_enabled(
    module_id="stt_right_inward", enabled=True, stage_id="enable_right_stt"
)
study.stages.add_run(RUN_DURATION_S, stage_id="drive_opposing").autosave(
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
