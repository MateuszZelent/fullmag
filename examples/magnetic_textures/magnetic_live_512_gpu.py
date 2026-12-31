"""Held 512 × 512 FDM GPU lattice for live-analysis timing, without relaxation.

This is an unrelaxed numerical workload, not an equilibrium or dynamics qualification.
The 10 × 10 square lattice is an initialization target. Check detected core counts
in the benchmark report before interpreting timing measurements.
"""
from __future__ import annotations

import fullmag as fm
from fullmag.model.texture_monitor import TextureMonitorConfig, TextureSupportSpec

BENCHMARK_GRID_SHAPE = (512, 512, 1)
EXPECTED_CORES = 100
CELL_M = (2.0e-9, 2.0e-9, 2.0e-9)
SIZE_M = (BENCHMARK_GRID_SHAPE[0] * CELL_M[0],
          BENCHMARK_GRID_SHAPE[1] * CELL_M[1], CELL_M[2])
LATTICE_M = SIZE_M[0] / 10
RUN_DURATION_S = 120 * 2.0e-15
SAMPLE_PERIOD_S = 20 * 2.0e-15

study = fm.study("magnetic_live_512_gpu")
study.storage(output_dir="/opt/fullmag/script-output/magnetic_textures/qualification/magnetic_live_512_gpu.zarr",
              data_format="zarr", existing_output="error")
study.engine("fdm")
study.device("gpu", precision="double")
study.mode("strict")
study.universe(mode="manual", size=SIZE_M, center=(0.0, 0.0, 0.0), padding=(0.0, 0.0, 0.0))
study.cell(*CELL_M)
study.pbc(x=False, y=False, z=False)
study.disable_demag()

film = study.geometry(fm.Box(size=SIZE_M, name="film_shape"), name="film", object_id="film")
film.Ms = 580.0e3
film.Aex = 15.0e-12
film.alpha = 0.10
film.Ku1 = 0.80e6
film.anisU = (0.0, 0.0, 1.0)
film.Dind = 3.0e-3
# Offset the square lattice by half a period so cores lie inside the edges.
film.m = (fm.texture.skyrmion_lattice(
    lattice_constant=LATTICE_M, radius=24.0e-9, wall_width=6.0e-9,
    lattice="square", kind="neel", chirality=1, core_polarity=-1,
).with_mapping(space="world", projection="object_local")
 .translate(0.5 * LATTICE_M, 0.5 * LATTICE_M, 0.0))

study.solver(integrator="rk4", fix_dt=2.0e-15, gamma=221_100.0)
study.runtime_metadata("magnetic_live_benchmark", {
    "expected_core_count": EXPECTED_CORES, "grid_shape": BENCHMARK_GRID_SHAPE,
    "purpose": "unrelaxed live analysis timing",
})
study.monitors.add_textures(
    monitor_id="magnetic-live-512-textures", name="magnetic_live_512_textures",
    stage_id="propagate", support=TextureSupportSpec(plane="xy", slice_mode="midplane", object_id="film"),
    every_s=SAMPLE_PERIOD_S, storage="tracks",
    config=TextureMonitorConfig(texture_family="lattice", max_cores=128), analysis_device="cpu",
)
study.stages.add_run(RUN_DURATION_S, stage_id="propagate").autosave(
    fm.StageAutosave(
        target="main", format="zarr", layout="continuous",
        table=fm.TableAutosave(t_sampl=SAMPLE_PERIOD_S, quantities=("t", "mx", "my", "mz", "e_total")),
        fields=(fm.FieldAutosave("m", every=SAMPLE_PERIOD_S),),
    )
)
study.interactive(True)
study.wait_for_solve(True)
