"""Resolve the motion of two Néel skyrmions in a chiral nanotrack.

The two cores have the same polarity. Equal and opposite in-plane fields
are applied to the two seed disks during the driven stage. The displacement
of each core is measured separately from the centre of the pair.
"""

from __future__ import annotations

import os

import fullmag as fm
from fullmag.model.texture_monitor import TextureMonitorConfig, TextureSupportSpec


LENGTH_M = 400.0e-9
WIDTH_M = 120.0e-9
THICKNESS_M = 2.0e-9
CELL_M = (2.0e-9, 2.0e-9, 2.0e-9)
DRIVE_FIELD_T = 8.0e-3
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

# Drive disjoint disks. Both fields share the stage clock and switch on together.
for seed, sign in ((left_seed, 1.0), (right_seed, -1.0)):
    study.field_drives.add(
        fm.RegionalFieldDrive(
            id=f"opposing-{seed.region_id}",
            name=f"Opposing drive on {seed.region_id}",
            target=fm.FieldTarget.region(seed.owner_object, seed.region_id),
            amplitude_B_T=DRIVE_FIELD_T,
            direction=(sign, 0.0, 0.0),
            spatial_profile=fm.UniformFieldProfile(),
            waveform=fm.Constant(),
            time_origin="stage_local",
            activation=fm.DriveActivation.stage_ids(["drive_opposing"]),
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
        "opposing_drive_field_T": DRIVE_FIELD_T,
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

study.stages.add_relax(
    stage_id="relax",
    algorithm="llg_overdamped",
    dt=2.0e-13,
    tolT=1.0e-5,
    max_steps=40_000,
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
