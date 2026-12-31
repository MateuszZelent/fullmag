"""Track two skyrmions in Control Room and replay their saved magnetization.

Start the live monitor before pressing Solve. The 320 ps run samples two
oppositely driven cores at 20 ps intervals, including the initial state.
Use this transient to compare positions and charge, not to infer a steady
drift velocity.
"""

from __future__ import annotations

import fullmag as fm
from fullmag.model.texture_monitor import TextureMonitorConfig, TextureSupportSpec


LENGTH_M = 160.0e-9
WIDTH_M = 80.0e-9
THICKNESS_M = 2.0e-9
CELL_M = (2.0e-9, 2.0e-9, 2.0e-9)
DRIVE_FIELD_T = 8.0e-3
RUN_DURATION_S = 3200 * 1.0e-13
SAMPLE_PERIOD_S = 200 * 1.0e-13

study = fm.study("magnetic_textures_two_cores_cpu_live")
study.interactive(True)
study.wait_for_solve(True)
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.storage(data_format="zarr", existing_output="error")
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
    fm.Cylinder(radius=19.0e-9, height=THICKNESS_M, name="left_seed_cyl").translate(
        (-35.0e-9, 0.0, 0.0)
    ),
    region_id="left-core-seed",
    priority=10,
)
left_seed.texture = (
    fm.texture.neel_skyrmion(
        radius=12.0e-9,
        wall_width=4.0e-9,
        chirality=1,
        core_polarity=-1,
    )
    .with_mapping(space="world", projection="object_local")
    .translate(-35.0e-9, 0.0, 0.0)
)

right_seed = track.add_region(
    "right_core_seed",
    fm.Cylinder(radius=19.0e-9, height=THICKNESS_M, name="right_seed_cyl").translate(
        (35.0e-9, 0.0, 0.0)
    ),
    region_id="right-core-seed",
    priority=11,
)
right_seed.texture = (
    fm.texture.neel_skyrmion(
        radius=12.0e-9,
        wall_width=4.0e-9,
        chirality=1,
        core_polarity=-1,
    )
    .with_mapping(space="world", projection="object_local")
    .translate(35.0e-9, 0.0, 0.0)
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
    integrator="rk4",
    fix_dt=1.0e-13,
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
    monitor_id="two-cores-cpu-live-textures",
    name="two_cores_cpu_live_textures",
    stage_id="drive_opposing",
    support=TextureSupportSpec(plane="xy", slice_mode="midplane", object_id="nanotrack"),
    every_s=SAMPLE_PERIOD_S,
    storage="tracks",
    config=TextureMonitorConfig(texture_family="skyrmion", max_cores=2),
    analysis_device="cpu",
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
