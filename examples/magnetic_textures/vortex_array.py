"""Dipolar-coupled 2x2 magnetic nanodisk vortex array for gyration synchronization.

Separates fixed nanodisk geometric centers (each disk has an immutable
``object_id``) from dynamic vortex-core displacements and checkerboard core
polarities during free gyrotropic ringdown after an in-plane field pulse.
"""

from __future__ import annotations

import os

import fullmag as fm
from fullmag.model.texture_monitor import TextureMonitorConfig, TextureSupportSpec


DISK_RADIUS_M = 80.0e-9
DISK_THICKNESS_M = 10.0e-9
PITCH_M = 200.0e-9
CELL_M = (4.0e-9, 4.0e-9, 5.0e-9)
PULSE_DURATION_S = 0.5e-9
RINGDOWN_DURATION_S = float(os.environ.get("FULLMAG_VORTEX_ARRAY_RINGDOWN_S", "8.0e-9"))
SAMPLE_PERIOD_S = float(os.environ.get("FULLMAG_VORTEX_ARRAY_SAMPLE_S", "25.0e-12"))

UNIVERSE_XY_M = 2.0 * PITCH_M + 2.0 * DISK_RADIUS_M + 40.0e-9

study = fm.study("magnetic_textures_vortex_array")
study.engine("fdm")
study.device(os.environ.get("FULLMAG_DEVICE", "auto"), precision="double")
study.mode("strict")
study.universe(
    mode="manual",
    size=(UNIVERSE_XY_M, UNIVERSE_XY_M, DISK_THICKNESS_M),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.cell(*CELL_M)
study.demag()

disk_manifest: list[dict[str, object]] = []
for ix, x_sign in enumerate((-0.5, 0.5)):
    for iy, y_sign in enumerate((-0.5, 0.5)):
        cx = x_sign * PITCH_M
        cy = y_sign * PITCH_M
        polarity = 1 if (ix + iy) % 2 == 0 else -1
        circulation = 1
        obj_id = f"disk_{ix}_{iy}"
        disk = study.geometry(
            fm.Cylinder(
                radius=DISK_RADIUS_M,
                height=DISK_THICKNESS_M,
                name=f"{obj_id}_shape",
            ).translate((cx, cy, 0.0)),
            name=obj_id,
            object_id=obj_id,
        )
        disk.Ms = 800.0e3
        disk.Aex = 13.0e-12
        disk.alpha = 0.01
        disk.m = (
            fm.texture.vortex(
                circulation=circulation,
                core_polarity=polarity,
                core_radius=10.0e-9,
            )
            .with_mapping(space="world", projection="object_local")
            .translate(cx, cy, 0.0)
        )
        disk_manifest.append(
            {
                "object_id": obj_id,
                "disk_center_m": [cx, cy],
                "disk_radius_m": DISK_RADIUS_M,
                "initial_polarity": polarity,
                "initial_circulation": circulation,
            }
        )

study.field_drives.add(
    fm.RegionalFieldDrive(
        id="inplane_kick_pulse",
        name="In-plane gyration excitation pulse",
        target=fm.FieldTarget.object("disk_0_0"),
        amplitude_B_T=8.0e-3,
        direction=(1.0, 0.0, 0.0),
        spatial_profile=fm.UniformFieldProfile(),
        waveform=fm.Constant(),
        time_origin="stage_local",
        activation=fm.DriveActivation.stage_ids(["kick"]),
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
    "magnetic_textures_vortex_array",
    {
        "pitch_m": PITCH_M,
        "disk_radius_m": DISK_RADIUS_M,
        "disks": disk_manifest,
    },
)

# Track each physical disk independently during ringdown.
for disk in disk_manifest:
    object_id = str(disk["object_id"])
    study.monitors.add_textures(
        monitor_id=f"{object_id}-textures",
        name=f"{object_id}_textures",
        stage_id="ringdown",
        support=TextureSupportSpec(plane="xy", slice_mode="midplane", object_id=object_id),
        every_s=SAMPLE_PERIOD_S,
        storage="tracks",
        config=TextureMonitorConfig(texture_family="vortex", max_cores=1),
        analysis_device="cpu",
    )

study.stages.add_relax(
    stage_id="relax",
    algorithm="llg_overdamped",
    dt=2.0e-13,
    tolT=1.0e-5,
    max_steps=50_000,
)
study.stages.add_run(PULSE_DURATION_S, stage_id="kick")
study.stages.add_run(RINGDOWN_DURATION_S, stage_id="ringdown").autosave(
    fm.StageAutosave(
        target="main",
        format="zarr",
        layout="continuous",
        table=fm.TableAutosave(
            t_sampl=SAMPLE_PERIOD_S,
            quantities=("t", "mx", "my", "mz", "e_demag", "e_total"),
        ),
        fields=(fm.FieldAutosave("m", every=SAMPLE_PERIOD_S),),
    )
)
