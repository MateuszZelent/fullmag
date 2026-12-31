"""Periodic seam crossing of a driven skyrmion for PBC stitching verification.

Places a Bloch skyrmion close to the periodic ``x`` boundary and advects it
across the seam so seam component stitching, continuous unwrapped positions,
and integer periodic ``image_shift`` records can be verified without velocity
spikes at the boundary wrap.
"""

from __future__ import annotations

import os

import fullmag as fm
from fullmag.model.texture_monitor import TextureMonitorConfig, TextureSupportSpec


LENGTH_M = 320.0e-9
WIDTH_M = 160.0e-9
THICKNESS_M = 4.0e-9
CELL_M = (4.0e-9, 4.0e-9, 4.0e-9)
CURRENT_A_M2 = float(os.environ.get("FULLMAG_PBC_CROSSING_CURRENT_A_M2", "-8.0e10"))
RUN_DURATION_S = float(os.environ.get("FULLMAG_PBC_CROSSING_DURATION_S", "4.0e-9"))
SAMPLE_PERIOD_S = float(os.environ.get("FULLMAG_PBC_CROSSING_SAMPLE_S", "40.0e-12"))

study = fm.study("magnetic_textures_pbc_crossing")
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
study.pbc(x=True, y=True, z=False)
study.disable_demag()
study.b_ext(0.0, 0.0, 0.16)

film = study.geometry(
    fm.Box(size=(LENGTH_M, WIDTH_M, THICKNESS_M), name="periodic_track_shape"),
    name="periodic_track",
    object_id="periodic_track",
)
film.Ms = 384.0e3
film.Aex = 3.25e-12
film.Dbulk = 0.583e-3
film.alpha = 0.02
# Seed near +x seam (+110 nm in [-160 nm, +160 nm]) so +x drift wraps across +160 nm -> -160 nm
film.m = (
    fm.texture.bloch_skyrmion(
        radius=28.0e-9,
        wall_width=9.0e-9,
        chirality=1,
        core_polarity=-1,
    )
    .with_mapping(space="world", projection="object_local")
    .translate(110.0e-9, 0.0, 0.0)
)

study.spin_torque(
    fm.ZhangLiSTT(
        current_density=(CURRENT_A_M2, 0.0, 0.0),
        degree=0.7,
        beta=0.08,
        id="pbc_advection_stt",
        target=fm.RegionRef("periodic_track"),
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
    "magnetic_textures_pbc_crossing",
    {
        "period_vectors_m": [[LENGTH_M, 0.0], [0.0, WIDTH_M]],
        "periodic_axes": [True, True],
        "initial_seed_x_m": 110.0e-9,
    },
)

# The monitor writes live tracks; saved magnetization remains available for replay.
study.monitors.add_textures(
    monitor_id="pbc_crossing-textures",
    name="pbc_crossing_textures",
    stage_id="cross_seam",
    support=TextureSupportSpec(plane="xy", slice_mode="midplane", object_id="periodic_track"),
    every_s=SAMPLE_PERIOD_S,
    storage="tracks",
    config=TextureMonitorConfig(texture_family="skyrmion", max_cores=4),
    analysis_device="cpu",
)

study.stages.set_spin_torque_enabled(
    module_id="pbc_advection_stt", enabled=False, stage_id="disable_stt_relax"
)
study.stages.add_relax(
    stage_id="relax",
    algorithm="llg_overdamped",
    dt=2.0e-13,
    tolT=1.0e-5,
    max_steps=40_000,
)
study.stages.set_spin_torque_enabled(
    module_id="pbc_advection_stt", enabled=True, stage_id="enable_stt_cross"
)
study.stages.add_run(RUN_DURATION_S, stage_id="cross_seam").autosave(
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
